---
title: Step clock — the sequencer timebase
summary: How the TR-8S sequencer gets from a tempo clock to a sound - tempo math, step advance, transport, the per-step decisions (motion, accent, probability, flam, sub-steps), and the note each hit sends to the second core and to MIDI.
status: draft
sources:
  - tr8s-team-update/docs/step-clock.md
  - tr8s-team-update/tasks/blocked/T10-step-clock.md
  - tr8s-team-update/tasks/done/T16-rtos-tasks.md
  - tr8s/analysis/section_accessors.md
  - tr8s/analysis/tempo_dispatch.md
parent: Internals
grand_parent: Analysis
nav_order: 5
---

# The step clock: how the sequencer advances a step

This note covers the sequencer timebase — what sets the tempo period, what advances the step
index, and how a tempo change propagates — and then follows a step until it becomes a sound.
Addresses (v3.00 ARM image, base `0x60000000`) are evidence only. The real-time core of the
sequencer runs partly in the second (`0x0100xxxx`, µT-Kernel/TCM) module; the main image holds
the control/UI bridge.

## Tempo-to-period math (observed)

Tempo is stored in **tenths of a BPM** and clamped to 40.0–300.0. A tempo converter (near
`0x60006264`) turns BPM into a hardware-counter period for one 24-PPQN MIDI clock:

- divide the stored value by 10 to get BPM;
- form microseconds per quarter note (minute in µs ÷ BPM);
- divide by 24 to get microseconds per MIDI clock;
- read a block-clock frequency from a hardware timer register (near `0x40026030`), scale by a
  fixed divisor (2,000,000), and multiply to get **counter ticks per MIDI clock**, rounded and
  cached in a small state record. [observed, step-clock / section_accessors]

So tempo modifies exactly one quantity: the hardware period, in counter ticks, of one 24-PPQN
clock. Everything downstream is counting (6 clocks per step at the 16th-note scale, 16 steps). A writing of the tempo
parameter triggers this recompute and sets a "tempo changed" flag. [observed] The converter is
reached only from parameter-set handlers (tempo parameter ids), i.e. it is the *tempo-parameter*
path, not the step loop itself. [observed, section_accessors]

**Shuffle** is a second, independent modifier of the same period: a shuffle parameter is turned
into a signed delta added to a base offset, which displaces where a step's event fires within the
step. [observed, step-clock]

## What advances the step index (observed)

In the main image, the step counter is a field in a clock object: step index at `+0x30`, step
count at `+0x08`, clocks-per-step at `+0x0C`, a sub-clock accumulator at `+0x28`. The advance
routine (near `0x600577FE`, entered from `0x60057930`) increments the sub-clock each timing-clock
event, and when it reaches the clocks-per-step value (6 at the 16th-note scale) it performs one sequencer step:
increment the step index and wrap it to zero at the step count. [observed, step-clock] This is a
counter clocked by timing-clock events — **not** an audio callback and **not** a task sleep loop.

The clocks-per-step value follows the pattern's **Scale** setting (parameter `0x3BA`). A routine at
`0x6005505C` looks it up in a four-entry table at `0x600B8960` and stores it in the clock object.
[observed; not yet confirmed on a unit]

| Scale (raw) | Clocks per step |
|---|---:|
| 8th triplet (0) | 8 |
| 16th triplet (1) | 4 |
| 16th (2) | 6 |
| 32nd (3) | 3 |

## Transport broadcast and tick distribution (observed)

The anchor strings `StepSeqStartEvent` / `StepSeqStopEvent` are the Start/Stop transport
handlers' debug format strings (reached by PC-relative `adr`, which is why a naive reference
scan missed them). [observed, T10] They do **not** mark the step advance; they mark the
transport broadcast:

- The Start handler builds the MIDI **Start** real-time byte (`0xFA`), the Stop handler builds
  **Stop** (`0xFC`); each timestamps the event from a free-running hardware timer (near
  `0x4010B000`) and loops over **13 "player" / clock-consumer instances** held in a RAM array
  (near `0x200006C4`), delivering the event to each. [observed, T10]
- Clock events wait in a ring. A loop in the TCM module (`0x0100FD5C`) empties it and passes each
  event to the same 13 instances through their clock handler (`0x60057B74`), which sorts MIDI
  clock, start, continue, stop and song position. [observed]

So the chain is: a clock event → the ring → the clock handler of each of 13 players → each player
advances its own position and plays its steps. Start/Stop transitions additionally broadcast
`0xFA`/`0xFC` (and, unless suppressed, `0xF8` clocks). [observed, T10]

## Where it runs (observed)

Two RTOS tasks form the control plane: **StepSeq** (the sequencer/step-clock engine) and
**SeqDisp** (sequencer LED/display refresh). The StepSeq task body waits on an event flag and
dispatches per-bit to post Start/Stop/sync commands into the TCM transport layer. [observed,
T10/T16] There is no dedicated audio-render task (see the RTOS note).

## What happens when a step fires (observed)

The player vtable is static (near `0x600CB760`). Its emit entry (`vtable+0x14`, `0x60055216`) is
called with the step index and the step's duration. It re-arms the live recorder (below), applies
motion values (`0x60055E0A`), then hands the step to the note player (`0x600557FE`).

The note player reads the step word, parameter `0x420 + track*16 + step`, and decides what to play:

```mermaid
flowchart TD
    A["Step word<br/>velocity + accent"] --> B{"Step chance<br/>passes?"}
    B -- no --> S["Silent"]
    B -- yes --> C{"Sub-step chance<br/>passes?"}
    C -- "no: drop flam / sub-step" --> D{"Track enabled,<br/>no roll held?"}
    C -- yes --> D
    D -- no --> S
    D -- yes --> E["Play the hit"]
    E -. "flam or sub-step:<br/>repeat after a delay" .-> D
```

- **Accent** adjusts the velocity first (`0x60055394`).
- **Probability** (`0x6005549C`) compares the chance of playing with a pseudo-random number from an
  additive generator (`0x60000620`). The generator is reseeded from a hardware timer
  (`0x6005589A`).
- **Flam and sub-steps** set a repeat count and an interval (`0x60055516`). The interval is the Flam
  Spacing delay for a flam, or the step's length divided by 2, 3 or 4 for a sub-step. A periodic
  tick handler (`0x60055858`) counts the interval down and plays each repeat.
- **ALT** picks the second of two notes for the instrument (`0x6004FD0C`).

![Hit times over two 1/16 steps at 120 BPM: plain steps land on a clock pulse, while shuffled steps, flams and sub-steps are played by a timer between pulses](../../assets/img/step-timing.svg)

*Two 1/16 steps at 120 BPM, calculated rather than measured. The flam is shown with a 28 ms spacing,
one of the nine Flam Spacing values. Shuffle (`0x60057754`) delays every second step, so that hit
also comes from the timer.*

The step word does **not** name the sample. That comes from the track's **kit Tone id** (parameter
near `0x7a7`), resolved to a PCM-table record downstream. [observed/inferred]

## From the step to the sound

Each hit (`0x60055752`) leaves the main core twice, as two short messages: [observed]

```mermaid
flowchart LR
    P["Note player<br/>StepSeq task"] -->|"59 9n note velocity"| M["MIDI out<br/>DIN and USB"]
    P -->|"19 90 note velocity"| R["Shared ring<br/>64 entries"]
    R --> C["CORE1<br/>receive and queue"]
    C --> L["Note table<br/>drum + ALT"]
    L --> V["DSP trigger<br/>and sample voices"]
```

1. **MIDI.** A note-on goes to the MIDI output queues through the message router (`0x60003970`).
2. **Sound.** A note-on goes to CORE1 (`0x010089A4` → `0x01008914` → `0x0100CE68` → `0x0100D01C`)
   through a 64-entry ring at `0xE0043040`, followed by a `sev` instruction. If the ring is full the
   note is dropped and a counter goes up. CORE0 does not wait for a reply.

CORE1 then turns the note into a voice:

- **Receive.** A handler (`0x01101942`) empties the ring and queues each message. [observed] That
  `sev` is what triggers this handler is [inferred].
- **Look up the note.** A 128-entry table (`0x01132B98`) gives the drum and whether it is the ALT
  sound; unlisted notes are marked as such. [observed] Its entries match the *Note Number* and
  *Note Number (ALT)* columns of Roland's MIDI Implementation Chart.
- **Pick the DSP.** Each drum always uses the same DSP (`0x60C0F8E8`): [observed]

  ![Drums by DSP: BD and SD on DSP 0, LT and MT on 1, HT, RS and TRIG on 2, HC, CH and RC on 3, OH and CC on 4](../../assets/img/drum-dsp-map.svg)

- **Trigger.** A routine in the DSP platform module (`0x60C12F94`) writes the ALT flag and a
  velocity-derived value into DSP memory, waits one sample, then writes zero. The trigger is
  therefore a pulse one sample wide. [observed] That every note reaches this routine is [inferred].
- **Start a sample**, for sounds that use one. `0x01105794` writes one block per voice: control at
  `0x411C0000 + voice*4`, routing and playback rate at `0x411CC000 + voice*0x20`, and the wave
  addresses at `0x41184000 + voice*0x20`. Each of the 11 drums has two sets of eight voices.
  [observed] The indirect port described in [DSP program runtime](dsp-runtime.md) may serve other
  kinds of voice; how the two relate is open.

## Live recording (observed)

The routine at `0x600565A8` is the live recorder. On every step it stores the step position and a
window of 80 % of the step's length. When the window ends, or the next step starts, it writes any
notes played during it into the pattern at that step (`0x6005604C`), but only while recording is on.

- Played notes collect in a table of up to twelve entries: note, velocity and time (`vtable+0x1C`).
- A second set of values, probably recorded knob motion, is written at the same moment
  (`0x600564A2`). [inferred]
- `vtable+0x24` (`0x6005534E`) only turns recording on or off for a player. The routine that calls it
  on all 13 (`0x01010484`) is not a clock pulse.

So a step that merely plays does not change the pattern.

*Correction:* earlier versions of this page called `0x600565A8` a gate engine, took these pattern
writes for the result of a fired step, and concluded that CORE0 never sends the note. They also said
no random generator was found for probability, and described `vtable+0x24` as the clock-pulse input.

## Known / inferred / unknown

- **Known (observed):** tempo→period math and clamp; the step-index advance; the Start/Stop
  handlers and the 13-instance broadcast; the clock-event ring; the per-step decisions; the two
  messages each hit sends; the shared ring and CORE1's receive handler; the note table; the
  one-sample trigger pulse; the sample-voice register blocks; the live recorder.
- **Inferred:** that `sev` raises CORE1's receive interrupt; that every note goes through the
  trigger-pulse routine.
- **Unknown:** the precise reload/accumulator arithmetic from cached period to pulse cadence; real
  timing from clock to audio; what the DSP programs do after the trigger.
- None of this has been measured on a unit.
