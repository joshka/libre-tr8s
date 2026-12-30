---
title: Sub-CPU
summary: "The small panel microcontroller: how its firmware travels inside the application image, how the main processor flashes it over a serial link, and what its peripherals say about its job."
status: draft
sources:
  - our static analysis of the v3.00 application image and of the embedded sub-CPU image
  - census of the sub-CPU image across all nine versions
  - read-only channel-4 live capture on a TR-8S running v3.00
parent: Internals
grand_parent: Analysis
nav_order: 11
---

# Sub-CPU

Besides the main ARM processor and the DSP side, the unit has a third, much smaller
microcontroller. Its firmware is not a separate file: it rides inside the application image and the
main processor installs it during an update. The addresses below are for v3.00 and are evidence
for where to look, not an invitation to patch.

## How the image is stored (observed)

The application image holds a flat block: a 32-bit size, twelve bytes of header, then an ordinary
Cortex-M image that starts with its vector table (initial stack pointer, then reset vector). The
size word sits 16 bytes before the vector table, which is also how the block can be found in any
version: look for a vector table whose reset vector points into the microcontroller's own flash
range.

| Property | Value |
|---|---|
| Load address in the microcontroller | start of its internal flash (`0x08000000`) |
| Size in v3.00 | 23,236 bytes (0x5AC4, the size the updater writes) |
| Language | C++ (the runtime's pure-virtual-call message is present) |
| Functions the analysis tool resolves | about 150 |

The size the updater writes (`0x5AC4`) equals the v3.00 block size, 23,236 bytes.

## Three builds in nine releases (observed)

Comparing the block across all nine versions finds exactly three distinct builds.

| Versions | Size (bytes) |
|---|---|
| 1.10 | 23,060 |
| 1.11, 1.13, 2.00, 2.01 | 23,076 |
| 2.03, 2.50, 2.51, 3.00 | 23,236 |

It changes at 1.11 and 2.03, and does not change at 2.00 (FM generator) or 3.00 (CR-78
instruments). **Inferred:** the big sound-engine releases did not need the sub-CPU, which fits a
role away from synthesis. See [Version history](../../concepts/version-history.md).

## How the main processor flashes it (observed)

The main processor drives the sub-CPU over one serial port. The frame shapes and the command bytes
match the standard serial bootloader that STM32-family parts ship in ROM, so the sub-CPU is
**inferred** to be an STM32 part and the main processor is acting as the host of that bootloader.

Frame shapes, all acknowledged one at a time:

```
command      cmd, then cmd XOR 0xFF
address      4 bytes big-endian, then the XOR of those 4 bytes
length pair  len-1, then (-len) & 0xFF
data         the bytes, then an XOR over (len-1) and the data
```

| Command | Complement | Purpose |
|---|---|---|
| `0x92` | `0x6D` | readout-unprotect handshake that opens an update |
| `0x43` | `0xBC` | erase, followed by a second phase with `0xFF` / `0x00` |
| `0x31` | `0xCE` | write a block |
| `0x11` | `0xEE` | read a block back |

Sequence: handshake, a first command, erase, write the image in 256-byte blocks starting at the
start of the sub-CPU's flash, then read every block back and compare. The on-screen log text
names the stages (erasing, writing, comparing, completed) and distinct errors for init, erase,
write and compare failures.

Two details worth knowing:

- Acknowledgement waits are bounded polls. A timeout shows up as "no ack" at the caller, not as a
  separate error code.
- The command names above come from the standard bootloader's published command set and from the
  device's own error strings, so they are **inferred**. The effect of the `0xFF` / `0x00` second
  erase phase was not established.

## Runtime panel link (observed)

Outside update mode the main processor talks to the panel sub-CPU over the same serial channel 4. The
main-side setup differs from the bootloader updater in one configuration word:

| Path | Main-CPU open routine | Config block | Control word `+0x04` |
|---|---|---|---|
| Runtime panel link | `0x600511ee` (via `0x6004c1ae`) | `0x600b855c`: `{0xB301, 0x0000, 0x0803, 0x030C, 0x2000}` | `0x0000` |
| STM32 bootloader updater | `0x6000255e` (same installer) | `0x6008ba9c`: `{0xB301, 0x0010, 0x0803, 0x030C, 0x2000}` | `0x0010` |

Both set the same pinmux (`0x40026558=0`, `0x40026A30=6`, `0x4002655C=0x806`) and channel placement
(channel 4 base `0x40022000`). Use of the updater's `+0x04 = 0x0010` value for the runtime link
produces corrupted received bytes.

The channel's receive ISR (`0x6004c01c`) acknowledges status bits before draining: when
`(base+0x04) & 0x3800` is set it writes `base+0x04 |= 0x8000`, then `base+0x14 |= 8` and
`base+0x14 |= 2`; it then reads `base+0x08` while the high byte of `base+0x18` is nonzero. A passive
poller needs the same acknowledgement or the link delivers only its first byte and then stalls.

The embedded sub-CPU image runs an event loop (`0x08004EA0`) that emits short frames through the
UART sender at `0x08004150`. The runtime vocabulary observed statically and confirmed live is:

- `FC` / `FE` (one byte): periodic heartbeats, generated from timer counters in the event loop.
- `80 <button_id> <state>`: button state change; state `1` = press, `0` = release. The handler at
  `0x08003D50` pushes changes from the button table into queue `0x20000D58`; the event loop sends
  the `80` frame.
- `92 <encoder_id> <delta + 0x40>`: relative encoder delta, encoded around zero `0x40` (for example
  `0x41` = +1, `0x3F` = -1). The handler at `0x08003E74` maps the encoder index and pushes the pair
  into queue `0x20000D08`.
- `90 <id> <low7>` / `91 <id> <high7>`: absolute 8-bit control value. Status `0x90` carries values
  `0x00..0x7F` directly; status `0x91` carries values `0x80..0xFF` with bit 7 stripped
  (`value - 0x80`). These come from queue `0x20000E28` and are used by potentiometers.
- `A0`..`A3` frames (queue `0x20000F70`) carry a third control class, including the
  pressure-sensitive pads. The frame is `[status, group, value_low7]`: status `A0`/`A1` selects
  group `0`, and `A2`/`A3` selects group `1`; bit 0 of the status carries bit 7 of the 8-bit value.
  On observed pressure-pad hits, group `0` sends `7F` on contact and `00` on release (contact/gate),
  while group `1` sends `7F` at onset and then decays through pressure readings before returning to
  `00` after release. The physical pad numbering and the exact contact/aftertouch split are still
  being mapped.

**SHIFT** and **CLEAR** do not come through channel 4; the main CPU scans them directly as GPIO
keys (ids `0x39` and `0x3a`) from the 3-record GPIO table at `0x6008c048`. The sub-CPU still
reports the other button's normal ID when a shifted combination is pressed, so shifted functions
are decoded by the main CPU rather than distinguished as separate sub-CPU button IDs.

Live hardware capture mapped all currently identified buttons, encoders, faders, knobs and the
pressure-sensitive pad; the complete control-ID table and frame formats are in
[Panel input map](panel-input-map.md).

## What its peripherals say

The sub-CPU uses these peripherals (addresses are for v3.00): [observed]

| Peripheral | Address | Used for |
|---|---|---|
| GPIO ports | `0x48000400`, `0x48000800`, `0x48000C00` | panel lines |
| analog-to-digital converter | `0x50040000` | knobs, faders and the pressure pad |
| serial port (USART1) | `0x40013800` | the link to the main processor |
| timer (TIM1) | `0x40012C00` | set up at start-up |
| low-power timer (LPTIM2) | `0x40009400` | set up at start-up |
| external-interrupt block | `0x40010400` | edge-triggered inputs |
| clock control, flash interface, power control | `0x40021000`, `0x40022000`, `0x40007000` | setup |
| unique device ID | `0x1FFF7590` | read once |

**The chip is probably an STM32L4.** [inferred] This combination of addresses, in particular the
converter, the second low-power timer and the unique ID, fits that family. It does not fit the
STM32F1, whose GPIO ports sit at `0x40010800` and up, or the STM32G0, whose GPIO ports sit at
`0x50000000`. The exact part is unknown: nobody has read the marking on the chip.

**It reads the analog controls.** [observed] The converter is set up at start-up (`0x08004D6E`) and
read in two places:

- `0x080043B4` steps through a list of inputs, one conversion each. The handler at `0x08003B24`
  scales the 10-bit results to 8 bits for the `90` / `91` knob and fader frames.
- `0x080037C0` reads one further input. Its handler (`0x08003EE8`) feeds the `A0`..`A3` pressure-pad
  frames.

**Role: panel controller.** It scans buttons, encoders, knobs, faders and the pressure pad, and
reports them over the serial link. This matches the live capture in
[Panel input map](panel-input-map.md). It is not part of the sound path.

*Correction:* earlier versions of this page said that the sub-CPU has no analog-to-digital converter
and does not read the knobs.

## Limits

- A peripheral can be reached through a computed pointer, so a peripheral missing from the table is
  not proof that it is unused.
- The chip family is inferred from addresses, not from a chip marking.
- Nothing here describes how to modify or reflash the sub-CPU, and the project documents no such
  procedure.
