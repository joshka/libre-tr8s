---
title: The .t8p export container
summary: Header, section-entry table and CRC scheme of the TR-8S pattern/kit export container (.t8p / .t8k family).
status: draft
sources:
  - clean-room analysis of real device exports (.t8p files)
  - cross-checked against the internal section-table map and header-writer behaviour
parent: Formats
grand_parent: Analysis
nav_order: 1
---

# The `.t8p` export container

`.t8p` is the file the TR-8S writes when you export patterns to the SD card
(`A:/ROLAND/TR-8S/EXPORT/PATTERN`). It is a small, self-describing section container: a
fixed-size header, a table of section entries, then the section payloads back to back. The same
container engine drives the sibling `.t8k` kit export and the whole-unit backup (see
[backup-container.md](backup-container.md)); only the magic and the set of sections differ.

All multi-byte integers are little-endian. All CRCs are standard CRC-32 (the common
zlib/PKZIP polynomial and convention); you can reproduce every stored CRC with
`zlib.crc32`.

## Header (0x40 bytes)

| offset | size | field | notes |
|---|---|---|---|
| `0x00` | 4 | magic | ASCII `T8P ` — four bytes, **trailing space included** |
| `0x04` | 4 | reserved | `0` |
| `0x08` | 4 | section count | number of entries that follow (6 for `.t8p`) |
| `0x0C` | 4 | reserved | `0` |
| `0x10` | 16 | name field | space-padded; unused by the parser in practice |
| `0x20` | 12 | unit id | unique ID of the panel chip in the unit that wrote the file (see below) |
| `0x2C` | 12 | reserved | `0` |
| `0x38` | 4 | CRC-32 of the entry table | over the concatenated section entries at `0x40…` |
| `0x3C` | 4 | CRC-32 of the header | over `header[0x00:0x3C]` (the 60 bytes before it) |

### The unit id at `0x20..0x2B`

**These twelve bytes identify the unit that wrote the file.** They are the 96-bit unique ID that ST
programs into every STM32, read from the panel chip. Addresses are for v3.00; read in the code, not
yet compared between two units.

1. The panel chip reads its ID from `0x1FFF7590` (panel firmware `0x080041FE`) and sends it to CORE0
   as 24 messages of 4 bits each, with status byte `E0`.
2. CORE0 collects them into three words at `0x6025C3F8` (`0x60004418`).
3. The header writer (`0x6000CD7E`) copies those words to `0x20`. Backups, pattern exports and kit
   exports all use this routine.

So every file from one unit carries the same value, whatever the content or date, and another unit's
files carry a different one. It is not the serial number printed on the unit.

**Before sharing an export or backup**, set these bytes to zero and recompute the header CRC at
`0x3C`. The import code never reads the value, and accepts zeros in emulation (see
[import-path.md](../internals/import-path.md)); this has not been tried on a unit. Files with user
samples may repeat the value in each `PCMT` record (see
[kit-tone-pcmt-records.md](kit-tone-pcmt-records.md)).

> **Correction.** Earlier versions of this page called this a constant of the firmware version,
> because exports made on the same firmware matched.

> **Superseded note.** Earlier drafts treated the per-entry word at `+0x10` (below) as an
> export-"mode"/type tag (`0x17`/`0x13`/`0x27`). That reading is **retracted**: those numbers were
> simply the item counts of each section. There is no separate single-object vs collection export
> mode — see the entry table.

## Section entry (0x20 bytes each, starting at 0x40)

Entries appear in the same order as the payloads that follow. Each entry fully describes one
section.

| offset | size | field | notes |
|---|---|---|---|
| `+0x00` | 4 | tag | ASCII FOURCC, space-padded: `NAME`, `PTN `, `KIT `, `TONE`, `PCMT`, `WAVE` |
| `+0x04` | 4 | reserved | `0` |
| `+0x08` | 4 | size | bytes of payload data that follow the entry; `= count * stride` |
| `+0x0C` | 4 | reserved | `0` |
| `+0x10` | 4 | **count** | number of items in the section (**not** a type tag) |
| `+0x14` | 4 | stride | per-item size in bytes |
| `+0x18` | 4 | CRC-32 of the payload | over the whole section data; see WAVE exception |
| `+0x1C` | 4 | CRC-32 of the entry | over `entry[0x00:0x1C]` (its own first 28 bytes) |

The payload CRC at `+0x18` is `0` for the `WAVE` section — there, `0` means "not computed", and
is the stored value you must write; it is not the CRC of the (large) sample data.

## Payload order

Immediately after the entry table come the section payloads, back to back, in entry order. A
section's payload is exactly `size` (= `count * stride`) bytes. There is no per-section header or
padding between payloads.

Standard `.t8p` section set and strides:

| tag | stride | contents |
|---|---|---|
| `NAME` | `0x10` | 16-byte pattern names, in order |
| `PTN ` | `0x5FB8` | pattern records — see [pattern-record.md](pattern-record.md) |
| `KIT ` | `0x520` | kit records — see [kit-tone-pcmt-records.md](kit-tone-pcmt-records.md) |
| `TONE` | `0x24` | tone records |
| `PCMT` | `0x40` | tone-to-sample descriptor records |
| `WAVE` | `0` (flat) | one `SMPL` block per sample — see [wave-samples.md](wave-samples.md) |

## The export is sparse

Only the items actually in use are packed, in order, with no fixed 128-slot table. The `count`
field tells you how many of each kind are present, and every entry's `size` divides evenly by its
`stride`. A typical pattern export might contain, for example, 23 patterns, 23 names, 19 kits, 39
tones, 39 PCMT descriptors and 39 `SMPL` blocks — each section's `count` set accordingly, and the
counts of related sections (names/patterns, tones/PCMT/WAVE) matching up.

## Writing / verifying a file (summary)

To verify a file:

1. Check `magic == "T8P "`.
2. Check `CRC32(header[0x00:0x3C]) == header[0x3C]`.
3. Read `section count` at `0x08`; read that many `0x20`-byte entries at `0x40`.
4. Check `CRC32(entry_table) == header[0x38]`.
5. For each entry, check `CRC32(entry[0x00:0x1C]) == entry[0x1C]`, and (except `WAVE`) check the
   payload CRC at `+0x18`.
6. Payload of entry `n` begins right after the previous payload; its length is `count * stride`.

To write a file, build the payloads first, fill each entry's `size`/`count`/`stride` and the two
CRCs, concatenate the entries and compute `0x38`, then write the header's unit id and
compute `0x3C` last.
