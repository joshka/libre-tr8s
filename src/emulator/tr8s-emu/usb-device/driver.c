// A sound device for the emulator's USB audio, as an Audio Server plug-in.
//
// It has two devices. "TR-8S (emulator)" is the one other programs record from, with the 14 channels
// a TR-8S sends. The other is hidden: the emulator plays the 14 channels into it as into any output,
// so the two sides need no connection of their own. Both share one clock, and what is written for a
// moment on it is read for the same moment.
#include <CoreAudio/AudioServerPlugIn.h>
#include <mach/mach_time.h>
#include <pthread.h>
#include <stdatomic.h>
#include <string.h>

enum { PLUGIN = kAudioObjectPlugInObject, HEARD, FED, HEARD_STREAM, FED_STREAM, OBJECTS };
enum { CHANNELS = 14, RATE = 96000, RING = 1 << 16, PERIOD = 1 << 14 };

// What the channels carry while `USB Audio` is INDIV, and ASGN where that differs.
static CFStringRef channel_name(UInt32 n) {
    static CFStringRef const names[CHANNELS] = {
        CFSTR("MIX L"), CFSTR("MIX R"), CFSTR("BD / ASSIGN 1"), CFSTR("SD / ASSIGN 2"), CFSTR("LT / ASSIGN 3"),
        CFSTR("MT / ASSIGN 4"), CFSTR("HT / ASSIGN 5"), CFSTR("RS / ASSIGN 6"), CFSTR("HC"), CFSTR("CH"), CFSTR("OH"),
        CFSTR("CC"), CFSTR("RC"), CFSTR("EXT IN"),
    };
    return names[n];
}

static float ring[RING][CHANNELS];
// The moments that the ring holds are from the first to the second, and never more than it has room for.
static _Atomic SInt64 ring_from, ring_to;
static UInt64 began;
static Float64 ticks_per_frame;
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static UInt32 running[OBJECTS];

static void ring_write(SInt64 at, UInt32 frames, const float *from) {
    SInt64 to = atomic_load_explicit(&ring_to, memory_order_relaxed);
    // After a gap, what came before it is no longer worth reading.
    if (at > to || at < atomic_load_explicit(&ring_from, memory_order_relaxed)) {
        atomic_store_explicit(&ring_from, at, memory_order_release);
    }
    for (UInt32 i = 0; i < frames; i++) {
        memcpy(ring[(at + i) % RING], from + i * CHANNELS, sizeof ring[0]);
    }
    atomic_store_explicit(&ring_to, at + frames, memory_order_release);
}

static void ring_read(SInt64 at, UInt32 frames, float *out) {
    SInt64 to = atomic_load_explicit(&ring_to, memory_order_acquire);
    SInt64 from = atomic_load_explicit(&ring_from, memory_order_acquire);
    if (from < to - RING) {
        from = to - RING;
    }
    for (UInt32 i = 0; i < frames; i++, out += CHANNELS) {
        if (at + i >= from && at + i < to) {
            memcpy(out, ring[(at + i) % RING], sizeof ring[0]);
        } else {
            memset(out, 0, sizeof ring[0]);
        }
    }
}

static AudioStreamBasicDescription format(void) {
    return (AudioStreamBasicDescription){
        .mSampleRate = RATE,
        .mFormatID = kAudioFormatLinearPCM,
        .mFormatFlags = kAudioFormatFlagsNativeFloatPacked,
        .mBytesPerPacket = CHANNELS * sizeof(float),
        .mFramesPerPacket = 1,
        .mBytesPerFrame = CHANNELS * sizeof(float),
        .mChannelsPerFrame = CHANNELS,
        .mBitsPerChannel = 32,
    };
}

// A property's value. A string is not retained yet.
typedef struct {
    UInt32 size;
    UInt32 item;
    Boolean string;
    union {
        UInt32 words[CHANNELS];
        Float64 number;
        CFStringRef text;
        AudioStreamBasicDescription format;
        AudioStreamRangedDescription ranged;
        AudioValueRange range;
        AudioChannelLayout layout;
        UInt8 bytes[sizeof(AudioChannelLayout) + CHANNELS * sizeof(AudioChannelDescription)];
    };
} Value;

static OSStatus words(Value *v, UInt32 count, const UInt32 *from) {
    v->size = count * sizeof(UInt32);
    v->item = sizeof(UInt32);
    memcpy(v->words, from, v->size);
    return 0;
}
#define WORDS(...) words(v, sizeof((UInt32[]){__VA_ARGS__}) / sizeof(UInt32), (UInt32[]){__VA_ARGS__})
#define NONE words(v, 0, (UInt32[]){0})

static OSStatus text(Value *v, CFStringRef s) {
    v->text = s;
    v->string = true;
    v->size = v->item = sizeof s;
    return 0;
}

static CFStringRef uid(AudioObjectID device) {
    return device == HEARD ? CFSTR("tr8s-emulator-usb") : CFSTR("tr8s-emulator-usb-feed");
}

static OSStatus plugin_value(const AudioObjectPropertyAddress *a, const void *qualifier, UInt32 qualifier_size, Value *v) {
    switch (a->mSelector) {
    case kAudioObjectPropertyBaseClass: return WORDS(kAudioObjectClassID);
    case kAudioObjectPropertyClass: return WORDS(kAudioPlugInClassID);
    case kAudioObjectPropertyOwner: return WORDS(kAudioObjectUnknown);
    case kAudioObjectPropertyManufacturer: return text(v, CFSTR("TR-8S emulator"));
    case kAudioObjectPropertyOwnedObjects:
    case kAudioPlugInPropertyDeviceList: return WORDS(HEARD, FED);
    case kAudioPlugInPropertyBoxList: return NONE;
    case kAudioPlugInPropertyTranslateUIDToBox: return WORDS(kAudioObjectUnknown);
    case kAudioPlugInPropertyResourceBundle: return text(v, CFSTR(""));
    case kAudioPlugInPropertyTranslateUIDToDevice: {
        CFStringRef wanted = qualifier && qualifier_size == sizeof wanted ? *(const CFStringRef *)qualifier : NULL;
        for (AudioObjectID d = HEARD; wanted && d <= FED; d++) {
            if (CFEqual(wanted, uid(d))) {
                return WORDS(d);
            }
        }
        return WORDS(kAudioObjectUnknown);
    }
    }
    return kAudioHardwareUnknownPropertyError;
}

static OSStatus device_value(AudioObjectID id, const AudioObjectPropertyAddress *a, Value *v) {
    AudioObjectID stream = id == HEARD ? HEARD_STREAM : FED_STREAM;
    AudioObjectPropertyScope scope = id == HEARD ? kAudioObjectPropertyScopeInput : kAudioObjectPropertyScopeOutput;
    // Neither device has anything in the other direction.
    Boolean ours = a->mScope == scope || a->mScope == kAudioObjectPropertyScopeGlobal;
    switch (a->mSelector) {
    case kAudioObjectPropertyBaseClass: return WORDS(kAudioObjectClassID);
    case kAudioObjectPropertyClass: return WORDS(kAudioDeviceClassID);
    case kAudioObjectPropertyOwner: return WORDS(PLUGIN);
    case kAudioObjectPropertyName: return text(v, id == HEARD ? CFSTR("TR-8S (emulator)") : CFSTR("TR-8S emulator feed"));
    case kAudioObjectPropertyManufacturer: return text(v, CFSTR("TR-8S emulator"));
    case kAudioDevicePropertyDeviceUID: return text(v, uid(id));
    case kAudioDevicePropertyModelUID: return text(v, CFSTR("tr8s-emulator"));
    case kAudioObjectPropertyOwnedObjects:
    case kAudioDevicePropertyStreams: return ours ? WORDS(stream) : NONE;
    case kAudioObjectPropertyControlList: return NONE;
    case kAudioDevicePropertyTransportType: return WORDS(kAudioDeviceTransportTypeVirtual);
    case kAudioDevicePropertyRelatedDevices: return WORDS(id);
    // The same for both, as they share a clock. The number itself means nothing.
    case kAudioDevicePropertyClockDomain: return WORDS('TR8S');
    case kAudioDevicePropertyDeviceIsAlive: return WORDS(1);
    case kAudioDevicePropertyDeviceIsRunning: {
        pthread_mutex_lock(&lock);
        UInt32 on = running[id] > 0;
        pthread_mutex_unlock(&lock);
        return WORDS(on);
    }
    // Only for programs that ask for it by name.
    case kAudioDevicePropertyDeviceCanBeDefaultDevice:
    case kAudioDevicePropertyDeviceCanBeDefaultSystemDevice: return WORDS(0);
    case kAudioDevicePropertyLatency:
    case kAudioDevicePropertySafetyOffset: return WORDS(0);
    case kAudioDevicePropertyIsHidden: return WORDS(id == FED);
    case kAudioDevicePropertyZeroTimeStampPeriod: return WORDS(PERIOD);
    case kAudioDevicePropertyNominalSampleRate:
        v->number = RATE;
        v->size = v->item = sizeof v->number;
        return 0;
    case kAudioDevicePropertyAvailableNominalSampleRates:
        v->range = (AudioValueRange){RATE, RATE};
        v->size = v->item = sizeof v->range;
        return 0;
    case kAudioObjectPropertyElementName:
        if (a->mScope != scope || a->mElement < 1 || a->mElement > CHANNELS) {
            return kAudioHardwareUnknownPropertyError;
        }
        return text(v, channel_name(a->mElement - 1));
    case kAudioDevicePropertyPreferredChannelsForStereo:
        return a->mScope == scope ? WORDS(1, 2) : kAudioHardwareUnknownPropertyError;
    case kAudioDevicePropertyPreferredChannelLayout: {
        if (a->mScope != scope) {
            return kAudioHardwareUnknownPropertyError;
        }
        v->size = v->item = offsetof(AudioChannelLayout, mChannelDescriptions) + CHANNELS * sizeof(AudioChannelDescription);
        memset(v->bytes, 0, v->size);
        v->layout.mChannelLayoutTag = kAudioChannelLayoutTag_UseChannelDescriptions;
        v->layout.mNumberChannelDescriptions = CHANNELS;
        for (UInt32 i = 0; i < CHANNELS; i++) {
            v->layout.mChannelDescriptions[i].mChannelLabel = i < 2 ? kAudioChannelLabel_Left + i : kAudioChannelLabel_Discrete_0 + i;
        }
        return 0;
    }
    }
    return kAudioHardwareUnknownPropertyError;
}

static OSStatus stream_value(AudioObjectID id, const AudioObjectPropertyAddress *a, Value *v) {
    switch (a->mSelector) {
    case kAudioObjectPropertyBaseClass: return WORDS(kAudioObjectClassID);
    case kAudioObjectPropertyClass: return WORDS(kAudioStreamClassID);
    case kAudioObjectPropertyOwner: return WORDS(id == HEARD_STREAM ? HEARD : FED);
    case kAudioObjectPropertyOwnedObjects: return NONE;
    case kAudioStreamPropertyIsActive: return WORDS(1);
    case kAudioStreamPropertyDirection: return WORDS(id == HEARD_STREAM);
    case kAudioStreamPropertyTerminalType: return WORDS(kAudioStreamTerminalTypeLine);
    case kAudioStreamPropertyStartingChannel: return WORDS(1);
    case kAudioStreamPropertyLatency: return WORDS(0);
    case kAudioStreamPropertyVirtualFormat:
    case kAudioStreamPropertyPhysicalFormat:
        v->format = format();
        v->size = v->item = sizeof v->format;
        return 0;
    case kAudioStreamPropertyAvailableVirtualFormats:
    case kAudioStreamPropertyAvailablePhysicalFormats:
        v->ranged = (AudioStreamRangedDescription){format(), {RATE, RATE}};
        v->size = v->item = sizeof v->ranged;
        return 0;
    }
    return kAudioHardwareUnknownPropertyError;
}

static OSStatus value(AudioObjectID id, const AudioObjectPropertyAddress *a, const void *qualifier, UInt32 qualifier_size, Value *v) {
    v->string = false;
    switch (id) {
    case PLUGIN: return plugin_value(a, qualifier, qualifier_size, v);
    case HEARD:
    case FED: return device_value(id, a, v);
    case HEARD_STREAM:
    case FED_STREAM: return stream_value(id, a, v);
    }
    return kAudioHardwareBadObjectError;
}

static HRESULT query_interface(void *driver, REFIID wanted, LPVOID *out);
static ULONG count(void *driver) {
    return 1;
}

static OSStatus initialize(AudioServerPlugInDriverRef d, AudioServerPlugInHostRef host) {
    mach_timebase_info_data_t base;
    mach_timebase_info(&base);
    ticks_per_frame = 1e9 / RATE * base.denom / base.numer;
    began = mach_absolute_time();
    return 0;
}

static OSStatus create_device(AudioServerPlugInDriverRef d, CFDictionaryRef about, const AudioServerPlugInClientInfo *client, AudioObjectID *out) {
    return kAudioHardwareUnsupportedOperationError;
}
static OSStatus destroy_device(AudioServerPlugInDriverRef d, AudioObjectID id) {
    return kAudioHardwareUnsupportedOperationError;
}
static OSStatus client(AudioServerPlugInDriverRef d, AudioObjectID id, const AudioServerPlugInClientInfo *client) {
    return id == HEARD || id == FED ? 0 : kAudioHardwareBadObjectError;
}
static OSStatus configuration(AudioServerPlugInDriverRef d, AudioObjectID id, UInt64 action, void *info) {
    return 0;
}

static Boolean has_property(AudioServerPlugInDriverRef d, AudioObjectID id, pid_t pid, const AudioObjectPropertyAddress *a) {
    Value v;
    return value(id, a, NULL, 0, &v) == 0;
}

static Boolean settable(const AudioObjectPropertyAddress *a) {
    switch (a->mSelector) {
    case kAudioDevicePropertyNominalSampleRate:
    case kAudioStreamPropertyIsActive:
    case kAudioStreamPropertyVirtualFormat:
    case kAudioStreamPropertyPhysicalFormat: return true;
    }
    return false;
}

static OSStatus is_settable(AudioServerPlugInDriverRef d, AudioObjectID id, pid_t pid, const AudioObjectPropertyAddress *a, Boolean *out) {
    Value v;
    *out = settable(a);
    return value(id, a, NULL, 0, &v);
}

static OSStatus property_size(AudioServerPlugInDriverRef d, AudioObjectID id, pid_t pid, const AudioObjectPropertyAddress *a, UInt32 qualifier_size, const void *qualifier, UInt32 *out) {
    Value v = {0};
    OSStatus err = value(id, a, qualifier, qualifier_size, &v);
    *out = err ? 0 : v.size;
    return err;
}

static OSStatus get_property(AudioServerPlugInDriverRef d, AudioObjectID id, pid_t pid, const AudioObjectPropertyAddress *a, UInt32 qualifier_size, const void *qualifier, UInt32 room, UInt32 *size, void *out) {
    Value v = {0};
    OSStatus err = value(id, a, qualifier, qualifier_size, &v);
    if (err) {
        return err;
    }
    if (v.size && room < v.item) {
        return kAudioHardwareBadPropertySizeError;
    }
    // Of a list, as many as there is room for.
    *size = room < v.size ? room - room % v.item : v.size;
    if (v.string) {
        CFRetain(v.text);
    }
    memcpy(out, v.bytes, *size);
    return 0;
}

// Everything has only one setting, so all there is to do is to refuse any other.
static OSStatus set_property(AudioServerPlugInDriverRef d, AudioObjectID id, pid_t pid, const AudioObjectPropertyAddress *a, UInt32 qualifier_size, const void *qualifier, UInt32 size, const void *data) {
    Value v = {0};
    OSStatus err = value(id, a, qualifier, qualifier_size, &v);
    if (err) {
        return err;
    }
    if (!settable(a)) {
        return kAudioHardwareUnsupportedOperationError;
    }
    if (size != v.size) {
        return kAudioHardwareBadPropertySizeError;
    }
    if (a->mSelector == kAudioStreamPropertyIsActive) {
        return 0;
    }
    if (a->mSelector == kAudioDevicePropertyNominalSampleRate) {
        return *(const Float64 *)data == RATE ? 0 : kAudioHardwareIllegalOperationError;
    }
    const AudioStreamBasicDescription *f = data;
    Boolean same = f->mSampleRate == RATE && f->mFormatID == v.format.mFormatID && f->mFormatFlags == v.format.mFormatFlags && f->mChannelsPerFrame == CHANNELS && f->mBitsPerChannel == 32;
    return same ? 0 : kAudioDeviceUnsupportedFormatError;
}

static OSStatus start_or_stop(AudioObjectID id, int by) {
    if (id != HEARD && id != FED) {
        return kAudioHardwareBadObjectError;
    }
    pthread_mutex_lock(&lock);
    if (by > 0 || running[id]) {
        running[id] += by;
    }
    pthread_mutex_unlock(&lock);
    return 0;
}
static OSStatus start_io(AudioServerPlugInDriverRef d, AudioObjectID id, UInt32 client) {
    return start_or_stop(id, 1);
}
static OSStatus stop_io(AudioServerPlugInDriverRef d, AudioObjectID id, UInt32 client) {
    return start_or_stop(id, -1);
}

// The clock runs from when the plug-in was loaded and never starts again, so that both devices agree.
static OSStatus zero_time_stamp(AudioServerPlugInDriverRef d, AudioObjectID id, UInt32 client, Float64 *sample, UInt64 *host, UInt64 *seed) {
    UInt64 periods = (UInt64)((mach_absolute_time() - began) / (ticks_per_frame * PERIOD));
    *sample = (Float64)periods * PERIOD;
    *host = began + (UInt64)(*sample * ticks_per_frame);
    *seed = 1;
    return 0;
}

static Boolean does(AudioObjectID id, UInt32 operation) {
    return (id == HEARD && operation == kAudioServerPlugInIOOperationReadInput) || (id == FED && operation == kAudioServerPlugInIOOperationWriteMix);
}
static OSStatus will_do(AudioServerPlugInDriverRef d, AudioObjectID id, UInt32 client, UInt32 operation, Boolean *will, Boolean *in_place) {
    *will = does(id, operation);
    *in_place = true;
    return 0;
}
static OSStatus begin_or_end(AudioServerPlugInDriverRef d, AudioObjectID id, UInt32 client, UInt32 operation, UInt32 frames, const AudioServerPlugInIOCycleInfo *cycle) {
    return 0;
}
static OSStatus do_io(AudioServerPlugInDriverRef d, AudioObjectID id, AudioObjectID stream, UInt32 client, UInt32 operation, UInt32 frames, const AudioServerPlugInIOCycleInfo *cycle, void *main, void *second) {
    if (!does(id, operation)) {
        return 0;
    }
    if (id == HEARD) {
        ring_read((SInt64)cycle->mInputTime.mSampleTime, frames, main);
    } else {
        ring_write((SInt64)cycle->mOutputTime.mSampleTime, frames, main);
    }
    return 0;
}

static AudioServerPlugInDriverInterface interface = {
    NULL, query_interface, count, count, initialize, create_device, destroy_device, client, client, configuration, configuration,
    has_property, is_settable, property_size, get_property, set_property, start_io, stop_io, zero_time_stamp,
    will_do, begin_or_end, do_io, begin_or_end,
};
static AudioServerPlugInDriverInterface *driver = &interface;

static HRESULT query_interface(void *d, REFIID wanted, LPVOID *out) {
    CFUUIDRef id = CFUUIDCreateFromUUIDBytes(NULL, wanted);
    Boolean known = CFEqual(id, IUnknownUUID) || CFEqual(id, kAudioServerPlugInDriverInterfaceUUID);
    CFRelease(id);
    *out = known ? &driver : NULL;
    return known ? S_OK : E_NOINTERFACE;
}

// Named in Info.plist.
__attribute__((visibility("default"))) void *tr8s_usb_create(CFAllocatorRef allocator, CFUUIDRef type) {
    return CFEqual(type, kAudioServerPlugInTypeUUID) ? &driver : NULL;
}
