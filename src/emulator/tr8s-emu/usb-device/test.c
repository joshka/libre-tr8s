// Loads the built plug-in as the audio server would, and passes sound through it. Installs nothing.
#include <CoreAudio/AudioServerPlugIn.h>
#include <CoreFoundation/CFPlugInCOM.h>
#include <mach/mach_time.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define CHECK(ok) do { if (!(ok)) { fprintf(stderr, "test.c:%d: %s\n", __LINE__, #ok); exit(1); } } while (0)
enum { PLUGIN = 1, HEARD, FED, TAKEN, HEARD_IN, HEARD_OUT, FED_OUT, TAKEN_IN, N = 512, SENT = 14, PLAYED = 8 };
static AudioServerPlugInDriverRef d;
static AudioServerPlugInHostInterface host;

static UInt32 get(AudioObjectID id, UInt32 what, UInt32 scope, UInt32 element, UInt32 room, void *out) {
    AudioObjectPropertyAddress a = {what, scope, element};
    UInt32 size = 0, got = 0;
    CHECK((*d)->HasProperty(d, id, 0, &a));
    CHECK((*d)->GetPropertyDataSize(d, id, 0, &a, 0, NULL, &size) == 0);
    CHECK((*d)->GetPropertyData(d, id, 0, &a, 0, NULL, room, &got, out) == 0);
    CHECK(got == size || (size > room && got <= room));
    return got;
}
static UInt32 word(AudioObjectID id, UInt32 what, UInt32 scope) {
    UInt32 v = 0;
    CHECK(get(id, what, scope, 0, 4, &v) == 4);
    return v;
}
static Boolean named(AudioObjectID id, UInt32 what, UInt32 scope, UInt32 element, CFStringRef want) {
    CFStringRef s = NULL;
    get(id, what, scope, element, sizeof s, &s);
    Boolean same = CFEqual(s, want);
    CFRelease(s);
    return same;
}
static void io(AudioObjectID stream, double at, float *sound) {
    static const AudioObjectID devices[] = {[HEARD_IN] = HEARD, [HEARD_OUT] = HEARD, [FED_OUT] = FED, [TAKEN_IN] = TAKEN};
    AudioObjectID id = devices[stream];
    // Only the time that counts for this direction is right.
    Boolean input = stream == HEARD_IN || stream == TAKEN_IN, will, in_place;
    AudioServerPlugInIOCycleInfo cycle = {.mInputTime.mSampleTime = input ? at : -1, .mOutputTime.mSampleTime = input ? -1 : at};
    UInt32 op = input ? kAudioServerPlugInIOOperationReadInput : kAudioServerPlugInIOOperationWriteMix;
    CHECK((*d)->WillDoIOOperation(d, id, 1, op, &will, &in_place) == 0 && will && in_place);
    CHECK((*d)->DoIOOperation(d, id, stream, 1, op, N, &cycle, sound, NULL) == 0);
}

// One direction: where it is written and read, how many channels it has, and what tells its sound apart.
typedef struct { AudioObjectID from, to; int channels; float mark; } Way;
static const Way to_computer = {FED_OUT, HEARD_IN, SENT, 1}, from_computer = {HEARD_OUT, TAKEN_IN, PLAYED, 101};

static float tone(const Way *w, long frame, int ch) {
    return w->mark + (float)ch + (float)(frame % 1000) / 1000;
}
static void write_from(const Way *w, long at) {
    static float sound[N * SENT];
    for (int i = 0; i < N; i++) for (int c = 0; c < w->channels; c++) sound[i * w->channels + c] = tone(w, at + i, c);
    io(w->from, at, sound);
}
// How many of the frames are what was written for that moment. All others must be silent.
static int read_from(const Way *w, long at) {
    static float sound[N * SENT + 1];
    int whole = 0, n = w->channels;
    memset(sound, 0xff, sizeof sound);
    sound[N * n] = 42;
    io(w->to, at, sound);
    CHECK(sound[N * n] == 42);
    for (int i = 0; i < N; i++) {
        int right = 0, silent = 0;
        for (int c = 0; c < n; c++) { right += sound[i * n + c] == tone(w, at + i, c); silent += sound[i * n + c] == 0; }
        CHECK(right == n || silent == n);
        whole += right == n;
    }
    return whole;
}

static void passes(const Way *w) {
    CHECK(read_from(w, 1000) == 0);
    write_from(w, 10000);
    write_from(w, 10000 + N);
    CHECK(read_from(w, 10000) == N && read_from(w, 10000 + N / 2) == N);
    CHECK(read_from(w, 10000 - 100) == N - 100);
    CHECK(read_from(w, 10000 + 2 * N - 100) == 100);
    // Long after, the ring's old sound must not be heard again.
    CHECK(read_from(w, 10000 + 65536) == 0);
    write_from(w, 90000);
    CHECK(read_from(w, 90000) == N && read_from(w, 90000 - N) == 0 && read_from(w, 10000) == 0);
    for (long t = 90000 + N; t < 90000 + 300 * N; t += N) {
        write_from(w, t);
        CHECK(read_from(w, t) == N);
    }
    CHECK(read_from(w, 90000) == 0);
}

int main(int argc, char **argv) {
    CFURLRef url = CFURLCreateFromFileSystemRepresentation(NULL, (const UInt8 *)argv[1], strlen(argv[1]), true);
    CFPlugInRef plugin = CFPlugInCreate(NULL, url);
    CHECK(plugin);
    CFArrayRef factories = CFPlugInFindFactoriesForPlugInTypeInPlugIn(kAudioServerPlugInTypeUUID, plugin);
    CHECK(factories && CFArrayGetCount(factories) == 1);
    IUnknownVTbl **unknown = CFPlugInInstanceCreate(NULL, CFArrayGetValueAtIndex(factories, 0), kAudioServerPlugInTypeUUID);
    CHECK(unknown);
    CHECK((*unknown)->QueryInterface(unknown, CFUUIDGetUUIDBytes(kAudioServerPlugInDriverInterfaceUUID), (LPVOID *)&d) == 0 && d);
    CHECK((*d)->Initialize(d, &host) == 0);

    UInt32 list[4], global = kAudioObjectPropertyScopeGlobal, in = kAudioObjectPropertyScopeInput, out = kAudioObjectPropertyScopeOutput;
    CHECK(get(PLUGIN, kAudioPlugInPropertyDeviceList, global, 0, sizeof list, list) == 12 && list[0] == HEARD && list[1] == FED && list[2] == TAKEN);
    CHECK(get(PLUGIN, kAudioPlugInPropertyDeviceList, global, 0, 7, list) == 4);
    static const struct { AudioObjectID in, out; } has[] = {[HEARD] = {HEARD_IN, HEARD_OUT}, [FED] = {0, FED_OUT}, [TAKEN] = {TAKEN_IN, 0}};
    for (UInt32 id = HEARD; id <= TAKEN; id++) {
        UInt32 all = 0;
        for (int way = 0; way < 2; way++) {
            UInt32 scope = way ? out : in, stream = way ? has[id].out : has[id].in, got = get(id, kAudioDevicePropertyStreams, scope, 0, 16, list);
            CHECK(got == (stream ? 4 : 0));
            CHECK(word(id, kAudioDevicePropertyDeviceCanBeDefaultDevice, scope) == 0);
            if (!stream) {
                continue;
            }
            all += got;
            CHECK(list[0] == stream && word(stream, kAudioObjectPropertyOwner, global) == id);
            CHECK(word(stream, kAudioStreamPropertyDirection, global) == !way);
            UInt32 channels = stream == HEARD_IN || stream == FED_OUT ? SENT : PLAYED;
            AudioStreamBasicDescription f;
            CHECK(get(stream, kAudioStreamPropertyVirtualFormat, global, 0, sizeof f, &f) == sizeof f);
            CHECK(f.mSampleRate == 96000 && f.mChannelsPerFrame == channels && f.mBytesPerFrame == 4 * channels);
            UInt8 layout[1024];
            CHECK(get(id, kAudioDevicePropertyPreferredChannelLayout, scope, 0, sizeof layout, layout) == 12 + channels * 20);
            AudioObjectPropertyAddress past = {kAudioObjectPropertyElementName, scope, channels + 1};
            CHECK(!(*d)->HasProperty(d, id, 0, &past));
        }
        CHECK(get(id, kAudioDevicePropertyStreams, global, 0, 16, list) == all);
        CHECK(word(id, kAudioDevicePropertyIsHidden, global) == (id != HEARD));
        AudioObjectPropertyAddress a = {kAudioDevicePropertyNominalSampleRate, global, 0};
        CHECK((*d)->SetPropertyData(d, id, 0, &a, 0, NULL, 8, &(Float64){96000}) == 0);
        CHECK((*d)->SetPropertyData(d, id, 0, &a, 0, NULL, 8, &(Float64){48000}) != 0);
        CHECK((*d)->StartIO(d, id, 1) == 0 && word(id, kAudioDevicePropertyDeviceIsRunning, global) == 1);
    }
    CHECK(named(HEARD, kAudioObjectPropertyName, global, 0, CFSTR("TR-8S (emulator)")));
    // Other programs remember the device by this one, so it must never change.
    CHECK(named(HEARD, kAudioDevicePropertyDeviceUID, global, 0, CFSTR("tr8s-emulator-usb")));
    // The app finds these two by theirs.
    CHECK(named(FED, kAudioDevicePropertyDeviceUID, global, 0, CFSTR("tr8s-emulator-usb-feed")));
    CHECK(named(TAKEN, kAudioDevicePropertyDeviceUID, global, 0, CFSTR("tr8s-emulator-usb-return")));
    CHECK(named(HEARD, kAudioObjectPropertyElementName, in, 3, CFSTR("BD / ASSIGN 1")) && named(HEARD, kAudioObjectPropertyElementName, in, 14, CFSTR("EXT IN")));
    CHECK(named(HEARD, kAudioObjectPropertyElementName, out, 1, CFSTR("MIX OUT L")) && named(HEARD, kAudioObjectPropertyElementName, out, 8, CFSTR("ASSIGN OUT 6")));

    // All devices tell the same time, and it passes at 96 kHz.
    Float64 at[2];
    UInt64 when[2], seed;
    mach_timebase_info_data_t base;
    mach_timebase_info(&base);
    CHECK((*d)->GetZeroTimeStamp(d, HEARD, 1, &at[0], &when[0], &seed) == 0);
    mach_wait_until(mach_absolute_time() + 400000000ull * base.denom / base.numer);
    CHECK((*d)->GetZeroTimeStamp(d, FED, 1, &at[1], &when[1], &seed) == 0);
    double rate = (at[1] - at[0]) / ((double)(when[1] - when[0]) * base.numer / base.denom / 1e9);
    CHECK(at[1] > at[0] && fabs(rate - 96000) < 0.1);

    // The second way must be silent until it is written, whatever went the first.
    passes(&to_computer);
    passes(&from_computer);
    CHECK(read_from(&to_computer, 90000 + 299 * N) == N);
    for (UInt32 id = HEARD; id <= TAKEN; id++) {
        CHECK((*d)->StopIO(d, id, 1) == 0 && word(id, kAudioDevicePropertyDeviceIsRunning, global) == 0);
    }
    puts("ok");
    return 0;
}
