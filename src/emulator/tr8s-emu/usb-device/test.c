// Loads the built plug-in as the audio server would, and passes sound through it. Installs nothing.
#include <CoreAudio/AudioServerPlugIn.h>
#include <CoreFoundation/CFPlugInCOM.h>
#include <mach/mach_time.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define CHECK(ok) do { if (!(ok)) { fprintf(stderr, "test.c:%d: %s\n", __LINE__, #ok); exit(1); } } while (0)
enum { PLUGIN = 1, HEARD, FED, HEARD_STREAM, FED_STREAM, N = 512, CH = 14 };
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
static void io(AudioObjectID id, double at, float *sound) {
    AudioServerPlugInIOCycleInfo cycle = {.mInputTime.mSampleTime = at, .mOutputTime.mSampleTime = at};
    UInt32 op = id == HEARD ? kAudioServerPlugInIOOperationReadInput : kAudioServerPlugInIOOperationWriteMix;
    Boolean will, in_place;
    CHECK((*d)->WillDoIOOperation(d, id, 1, op, &will, &in_place) == 0 && will && in_place);
    CHECK((*d)->DoIOOperation(d, id, id + 2, 1, op, N, &cycle, sound, NULL) == 0);
}
static float tone(long frame, int ch) {
    return (float)(ch + 1) + (float)(frame % 1000) / 1000;
}
static void write_from(long at) {
    static float sound[N][CH];
    for (int i = 0; i < N; i++) for (int c = 0; c < CH; c++) sound[i][c] = tone(at + i, c);
    io(FED, at, sound[0]);
}
// How many of the frames are what was written for that moment. All others must be silent.
static int read_from(long at) {
    static float sound[N][CH];
    int whole = 0;
    memset(sound, 0xff, sizeof sound);
    io(HEARD, at, sound[0]);
    for (int i = 0; i < N; i++) {
        int right = 0, silent = 0;
        for (int c = 0; c < CH; c++) { right += sound[i][c] == tone(at + i, c); silent += sound[i][c] == 0; }
        CHECK(right == CH || silent == CH);
        whole += right == CH;
    }
    return whole;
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
    CHECK(get(PLUGIN, kAudioPlugInPropertyDeviceList, global, 0, sizeof list, list) == 8 && list[0] == HEARD && list[1] == FED);
    CHECK(get(PLUGIN, kAudioPlugInPropertyDeviceList, global, 0, 7, list) == 4);
    for (UInt32 id = HEARD; id <= FED; id++) {
        UInt32 scope = id == HEARD ? in : out;
        CHECK(get(id, kAudioDevicePropertyStreams, scope, 0, 16, list) == 4 && list[0] == id + 2);
        CHECK(get(id, kAudioDevicePropertyStreams, id == HEARD ? out : in, 0, 16, list) == 0);
        CHECK(word(id, kAudioDevicePropertyIsHidden, global) == (id == FED));
        CHECK(word(id, kAudioDevicePropertyDeviceCanBeDefaultDevice, scope) == 0);
        CHECK(word(id + 2, kAudioStreamPropertyDirection, global) == (id == HEARD));
        AudioStreamBasicDescription f;
        CHECK(get(id + 2, kAudioStreamPropertyVirtualFormat, global, 0, sizeof f, &f) == sizeof f);
        CHECK(f.mSampleRate == 96000 && f.mChannelsPerFrame == CH && f.mBytesPerFrame == 4 * CH);
        AudioObjectPropertyAddress a = {kAudioDevicePropertyNominalSampleRate, global, 0};
        CHECK((*d)->SetPropertyData(d, id, 0, &a, 0, NULL, 8, &(Float64){96000}) == 0);
        CHECK((*d)->SetPropertyData(d, id, 0, &a, 0, NULL, 8, &(Float64){48000}) != 0);
        CHECK((*d)->StartIO(d, id, 1) == 0 && word(id, kAudioDevicePropertyDeviceIsRunning, global) == 1);
    }
    CHECK(named(HEARD, kAudioObjectPropertyName, global, 0, CFSTR("TR-8S (emulator)")));
    CHECK(named(FED, kAudioDevicePropertyDeviceUID, global, 0, CFSTR("tr8s-emulator-usb-feed")));
    CHECK(named(HEARD, kAudioObjectPropertyElementName, in, 3, CFSTR("BD / ASSIGN 1")) && named(HEARD, kAudioObjectPropertyElementName, in, 14, CFSTR("EXT IN")));
    UInt8 layout[1024];
    CHECK(get(HEARD, kAudioDevicePropertyPreferredChannelLayout, in, 0, sizeof layout, layout) == 12 + CH * 20);

    // Both devices tell the same time, and it passes at 96 kHz.
    Float64 at[2];
    UInt64 when[2], seed;
    mach_timebase_info_data_t base;
    mach_timebase_info(&base);
    CHECK((*d)->GetZeroTimeStamp(d, HEARD, 1, &at[0], &when[0], &seed) == 0);
    mach_wait_until(mach_absolute_time() + 400000000ull * base.denom / base.numer);
    CHECK((*d)->GetZeroTimeStamp(d, FED, 1, &at[1], &when[1], &seed) == 0);
    double rate = (at[1] - at[0]) / ((double)(when[1] - when[0]) * base.numer / base.denom / 1e9);
    CHECK(at[1] > at[0] && fabs(rate - 96000) < 0.1);

    CHECK(read_from(1000) == 0);
    write_from(10000);
    write_from(10000 + N);
    CHECK(read_from(10000) == N && read_from(10000 + N / 2) == N);
    CHECK(read_from(10000 - 100) == N - 100);
    CHECK(read_from(10000 + 2 * N - 100) == 100);
    // Long after, the ring's old sound must not be heard again.
    CHECK(read_from(10000 + 65536) == 0);
    write_from(90000);
    CHECK(read_from(90000) == N && read_from(90000 - N) == 0 && read_from(10000) == 0);
    for (long t = 90000 + N; t < 90000 + 300 * N; t += N) {
        write_from(t);
        CHECK(read_from(t) == N);
    }
    CHECK(read_from(90000) == 0);
    for (UInt32 id = HEARD; id <= FED; id++) {
        CHECK((*d)->StopIO(d, id, 1) == 0 && word(id, kAudioDevicePropertyDeviceIsRunning, global) == 0);
    }
    puts("ok");
    return 0;
}
