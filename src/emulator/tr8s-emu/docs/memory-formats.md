# Kits, samples and memory dumps

What is in the two memory files the emulator takes, for reading a dump, changing one or making one from nothing. You don't need
this page to use the emulator: without dumps it [starts with an empty memory](../README.md#start).

| File | What it is | Size |
| --- | --- | --- |
| `--flash FILE` | the boot flash: firmware, patterns, kits, names and settings | 16 MB, all of it |
| `--nor FILE` | the sample flash: recorded sounds | from its start; 11 MB or more, up to 64 MB |

Both are plain copies, byte for byte, without a header. Numbers of more than one byte have the low byte first. This is v3.00;
other versions may differ. **Confirmed**, **likely** and **guess** mean what they do in the
[hardware notes](hardware.md).

A pattern, a kit export or a backup from the SD card is another kind of file, which neither option takes. Put it on a
[card image](../README.md#sd-card) and use the firmware's own import or restore.

## The boot flash

| At | What | Confidence |
| --- | --- | --- |
| `0x060000` | the main firmware. The emulator puts the image you give it here, over what the dump has | confirmed |
| `0xA00000` | `PTN`: 128 patterns of `0x5FB8` bytes | confirmed |
| `0xD00000` | `KIT`: 128 kits of `0x520` bytes | confirmed |
| `0xD30000` | `TONE`: 1,024 sound names of `0x24` bytes | confirmed |
| `0xD40000` | `PCMT`: 1,024 sample descriptions of `0x40` bytes | confirmed |
| `0xD60000` | `SYS`: settings, `0x2F0` bytes | confirmed |

Each of the five stores starts with a header of 32 bytes, and the records follow it. So kit `n`, from 1, is at
`0xD00020 + (n - 1) * 0x520`.

| Header | What |
| --- | --- |
| `+0x00` | CRC-32 of the header from `+0x04` to `+0x1F` |
| `+0x04` | how often it was saved |
| `+0x08` | 0 |
| `+0x0C` | length of the records together |
| `+0x10` | CRC-32 of the records |
| `+0x14` | `STRG` |
| `+0x18` | 1 for `PTN`, `KIT` and `PCMT`, 0 for `TONE` and `SYS` |
| `+0x1C` | the tag, padded with a space |

It is the usual CRC-32, as in zip files. **After changing a record, work out the one at `+0x10` first and then the one at
`+0x00`.** If any store is wrong, v3.00 says “Sys Mem Damaged!” at every start.

`tr8s/src/empty.rs` writes all five from nothing, and is the shortest example. Patterns aren't described here; libre-tr8s has
[a page on them](https://github.com/marekstodolny/libre-tr8s/blob/main/docs/analysis/formats/pattern-record.md).

## A kit

`0x520` bytes. Tracks are always in the order BD, SD, LT, MT, HT, RS, HC, CH, OH, CC, RC.

| At | What |
| --- | --- |
| `0x000` | name, 16 characters. A kit without one shows as KIT_001 and so on |
| `0x010` | [settings of the whole kit](#settings-of-the-whole-kit) |
| `0x184` | 11 [tracks](#a-track) of `0x34` bytes |
| `0x3C0` | 11 [track effects](#a-tracks-effect) of `0x20` bytes |

The positions are **confirmed**: v3.00 wrote kits as text in which every byte told its own position. The test
`kit_settings_are_where_the_page_says` repeats that for a selection. The names are the firmware's own.

“Otherwise” is what the firmware shows for a value outside the range. Bytes that aren't listed have no setting; leave them as
they are, or 0.

### Settings of the whole kit

| At | Setting | Values | Otherwise |
| --- | --- | --- | --- |
| `0x010` | Level | 0–127; 0 is off, 107 is 0 dB, 127 is +10 dB | 107 |
| `0x011` | Group (Master) | 0 none, 1–11 a track | 0 |
| `0x012` | Group (Slave) | 2 bytes, likely a bit for each track | |
| `0x014` | Inst Group, 11 × 2 bytes | likely a bit for each track | |
| `0x02A` | Colour, one a track | 0 red, 1 orange, 2 yellow, 3 lime, 4 green, 5 sky blue, 6 light blue, 7 blue, 8 purple, 9 magenta, 10 pink, 11 white | by track |
| | **Reverb** | | |
| `0x044` | Type | 0 AMBI, 1 ROOM, 2 HALL1, 3 HALL2, 4 PLATE, 5 MOD, 6 HA-DOU | 2 |
| `0x045` | Time | 0–255 | |
| `0x046` | Level | 0–255 | |
| `0x047` | Pre Delay | 0–100 ms | 20 |
| `0x048` | LowCut | 0 flat, 1–17 for 20 to 800 Hz | 2 |
| `0x049` | HighCut | 0–13 for 630 Hz to 12.5 kHz, 14 flat | 11 |
| `0x04A` | Density | 0–10 | 10 |
| | **Delay** | | |
| `0x06C` | Type | 0 DLY, 1 PAN, 2 TAPE ECHO, 3 PITCH SHFT | 0 |
| `0x06D` | TempoSync | 0 off, 1 on | 0 |
| `0x06E` | Level | 0–255 | |
| `0x06F` | Time | 0–255 | |
| `0x070` | Feedback | 0–255 | |
| `0x071` | HighCut | as the reverb's | 7 |
| `0x072` | H Damp | 0–80 for 0 to −40 dB by halves, 81 off | 0 |
| `0x073` | H DampF | 0–13 for 630 Hz to 12.5 kHz | 13 |
| `0x074` | L Damp | as H Damp | 0 |
| `0x075` | L DampF | 0–10 for 80 to 800 Hz | 0 |
| `0x076` | Tap Time | 0–100 % | 50 |
| `0x077` | Mode | 0 S, 1 M, 2 L, 3 S+M, 4 S+L, 5 M+L, 6 S+M+L | 1 |
| `0x078` | Bass | 0–30 for −15 to +15 dB | 15 |
| `0x079` | Treble | as Bass | 15 |
| `0x07A` | Pan S, Pan M, Pan L | 0 left to 255 right; 127 and 128 are the centre | |
| `0x07D` | Tape Dist | 0–8 | 4 |
| `0x07E` | W/F Rate, W/F Depth | 0–255 | |
| `0x080` | Reverb Send | 0–255 | |
| `0x081` | Coarse | 201–237 for −24 to +12 semitones; 225 is none | 224 |
| `0x082` | Fine | 1–201 for −100 to +100 cents; 101 is none | 101 |
| | **Master effect** | | |
| `0x0A0` | Type | 0 COMPRESSOR, 1 DRIVE, 2 OVERDRIVE, 3 DISTORTION, 4 FUZZ, 5 CRUSHER, 6 PHASER, 7 FLANGER, 8 TRANSIENT, 9 TRANSIENT2, 10 LPF, 11 HPF, 12 LPF/HPF, 13 L BOOST, 14 H BOOST, 15 L/H BOOST, 16 ISOLATOR, 17 SBF, 18 NOISE, 19 FATTENER, 20 VINYL SIM | 11 |
| `0x0A1` | Sw | 0 off, 1 on | 0 |
| `0x0B4` | Ctrl: which of the next ones the knob turns | 0–15 | 0 |
| `0x0B5` | 24 settings; what each does depends on the type | 0–255 | |
| | **EXT IN** | | |
| `0x0D0` | SideChnSrc | 0–10 a track, 11 the trigger track | 0 |
| `0x0D1` | SideChnType | 0–7, shown as 1–8 | 0 |
| `0x0D2` | SideChnDpt | 0–255 | |
| `0x0D3` | Gain | 0 off, 1–161 for −40 to +40 dB by halves; 81 is 0 dB | 81 |
| `0x0D4` | Pan | as the delay's | |
| `0x0D5` | ReverbSend, DelaySend | 0–255 | |
| | **LFO** | | |
| `0x0F8` | Waveform | 0 SIN, 1 TRI, 2 SAW, 3 SQR, 4 S&H | 0 |
| `0x0F9` | Rate | 0–255 | |
| `0x0FA` | Tempo Sync | 0 off, 1 on | 1 |
| | **CTRL knobs** | | |
| `0x11C` | Sel: what they turn | 0 off, 1 Pan, 2 Reverb Send, 3 Delay Send, 4 LFO Depth, 5 InstFX, 6 User | 0 |
| `0x11D` | User 1, one a track | 0 off, 1–5 as Sel, 6–60 a setting of the sound | 0 |
| `0x128` | User 2 | same | 0 |
| `0x133` | User 3 | same | 0 |
| `0x13E` | User 4 | same | 0 |
| | **Outputs** | | |
| `0x16C` | Output, one a track, then EXT IN | 0 MIX, 1–6 ASSIGN 1 to 6, 7–9 ASSIGN A to C | 0 |
| `0x178` | Ref, one a track | 0 off, 1–11 a track. What it does isn't known | 0 |

### A track

Track `t`, from 0 for BD, starts at `0x184 + t * 0x34`.

| At | Setting | Values | Otherwise |
| --- | --- | --- | --- |
| `+0x00` | Tone, 2 bytes | 0–623 a built-in sound, 624–1,023 a sample of the user's. The panel shows one more | |
| `+0x02` | Tune | 0–255; 128 is none | |
| `+0x03` | Decay | 0–255 | |
| `+0x04` | Level | 0–255 | |
| `+0x05` | Gain | as EXT IN's | 81 |
| `+0x06` | Pan | as the delay's | |
| `+0x07` | Reverb Send, Delay Send | 0–255 | |
| `+0x09` | LFO Sw | 0 off, 1 on | 1 |
| `+0x0A` | LFO: what it moves | 0 off, 1 Tune, 2 Decay, 3 Level, 4 Pan, 5 Reverb Send, 6 Delay Send, 7 InstFX, 8–62 a setting of the sound | 1 |
| `+0x0B` | LFO Depth | 0–255; 128 is none | |
| `+0x0C` | Category Lock | 0 off, 1 on | 0 |
| `+0x1C` | 24 settings; what each does depends on the sound | 0–255 | |

The level of the kit that is loaded follows its fader, so it can differ from the one stored.

### A track's effect

Track `t` has it at `0x3C0 + t * 0x20`.

| At | Setting | Values | Otherwise |
| --- | --- | --- | --- |
| `+0x00` | Type | 0 COMPRESSOR, 1 DRIVE, 2 CRUSHER, 3 COMP+DRV, 4 TRANSIENT, 5 LPF, 6 HPF, 7 LPF/HPF, 8 L BOOST, 9 H BOOST, 10 L/H BOOST, 11 ISOLATOR, 12 THRU, 13 SATURATOR, 14 FREQ SHIFT, 15 RING MOD, 16 SPREAD | 12 |
| `+0x04` | Ctrl | only 0. Its place is likely: the text always shows the same | 0 |
| `+0x05` | 24 settings; what each does depends on the type | 0–255 | |

## Imported samples

A sample is in three places: its sound in the sample flash, and a record with the same number in `TONE` and in `PCMT`. The
number is the one a kit's track holds. The first import gets 624; the 624 records before it are the built-in sounds, whose
`PCMT` is all 0.

| `TONE` | What |
| --- | --- |
| `+0x00` | name, 16 characters, filled up with 0 or spaces |
| `+0x10` | category |
| `+0x11` | type: 2 for an import |
| `+0x12` | loop, 0 off |

| `PCMT` | What | Mono example |
| --- | --- | --- |
| `+0x00` | where the left channel or the only one starts in the sample flash | `0xD00000` |
| `+0x04` | where the right one starts; the same as the left for mono | `0xD00000` |
| `+0x08` | bytes in one channel | 44,100 |
| `+0x0C` | first sample | 0 |
| `+0x10` | last sample | 22,049 |
| `+0x14` | the last sample there is | 22,049 |
| `+0x18` | samples per second | 44,100 |
| `+0x1C` | channels, 1 or 2 | 1 |
| `+0x1D` | gain: 18 after an import, which libre-tr8s has as 0 dB | 18 |
| `+0x20` | an ID of 16 bytes. The first 12 are likely the serial number of the panel's chip, so **they identify the unit** | |

The sound is 16-bit, low byte first, without a header. Stereo is the whole left channel and then the whole right one. The first
import into an empty flash goes to `0xD00000`. **Confirmed** in the emulator with half a second at 44.1 kHz:
`a_card_can_be_formatted_and_a_sample_imported_from_it` has the mono one; the stereo one was tried by hand.

Changing `PCMT` or `TONE` in a dump needs new checksums, as above. The sample flash has none that we know of.

## Built-in recordings

They likely all come before `0xD00000` in the sample flash. The firmware image has the list of them, so a dump alone
doesn't say where each is. Most are compressed to a byte a sample. [Recordings](hardware.md#recordings) in the hardware
notes has how, and how they are played.

A dump that ends early still works: [stand-ins](../README.md#what-runs-and-what-is-modelled) play for the recordings that it lacks.
