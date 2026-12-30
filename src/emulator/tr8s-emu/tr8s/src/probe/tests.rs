use super::*;
use crate::decode::Op;

const CODE: u32 = 0x6000_1000;
const RET: u32 = CODE + 0x101;
const STACK: u32 = 0x2000_8000;
const BUFFER: u32 = 0x2000_2100;
const RETURN: u16 = 0x4770; // bx lr

fn program(halfwords: &[u16]) -> Vec<u8> {
    halfwords.iter().flat_map(|h| h.to_le_bytes()).collect()
}

fn frame(code: &[u16]) -> (Bus, Cpu) {
    let mut bus = Bus::new();
    bus.load(CODE, &program(code));
    let mut cpu = Cpu::new(0);
    cpu.start(STACK, CODE);
    cpu.r[14] = RET;
    cpu.r[0] = BUFFER;
    cpu.r[1] = 0x1122_3344;
    cpu.r[2] = 0xaa55;
    (bus, cpu)
}

#[test]
fn restores_unaligned_overlapping_stores_and_invalidates_code() {
    // str r1,[r0]; strh r2,[r0,#2]; strb r2,[r0,#1]; bx lr
    let (mut bus, mut cpu) = frame(&[0x6001, 0x8042, 0x7042, RETURN]);
    cpu.r[0] = BUFFER + 1;
    bus.load(BUFFER, &program(&[0xbf00, 0xbf00, 0xbf00]));
    let before = bus.slice(BUFFER, 6).to_vec();
    assert_eq!(bus.fetch(BUFFER).op, Op::Nop);
    let done = call(&mut bus, &cpu, CODE, 4).unwrap();
    assert_eq!(done.cpu.pc, RET & !1);
    assert_eq!(done.instructions, 4);
    assert_eq!(
        done.changes,
        BTreeMap::from([
            (BUFFER + 1, 0x44),
            (BUFFER + 2, 0x55),
            (BUFFER + 3, 0x55),
            (BUFFER + 4, 0xaa)
        ])
    );
    assert_eq!(bus.slice(BUFFER, 6), before);
    assert_eq!(bus.fetch(BUFFER).op, Op::Nop);
    assert_eq!(cpu.pc, CODE);
}

#[test]
fn locals_are_private_but_writes_to_incoming_stack_arguments_are_not() {
    // push {r1,lr}; str r2,[sp,#12]; pop {r1,pc}
    let (mut bus, cpu) = frame(&[0xb502, 0x9203, 0xbd02]);
    let done = call(&mut bus, &cpu, CODE, 3).unwrap();
    assert_eq!(done.stack_bytes, 8);
    assert_eq!(
        done.changes,
        BTreeMap::from([(STACK + 4, 0x55), (STACK + 5, 0xaa)])
    );
    assert_eq!(bus.slice(STACK - 8, 16), [0; 16]);
    // An unallocated write after a push/pop must compare with the byte
    // present on *entry*, not the local value still in deallocated storage.
    bus.load(CODE, &program(&[0xb402, 0xbc02, 0x6001, RETURN]));
    let mut cpu = cpu;
    cpu.r[0] = STACK - 4;
    let done = call(&mut bus, &cpu, CODE, 4).unwrap();
    assert_eq!(done.changes.len(), 4);
    assert_eq!(bus.peek32(STACK - 4), 0);
}

#[test]
fn aborts_leave_no_ram_event_or_reservation_changes() {
    // str r1,[r0]; sev; ldrex r3,[r0]; ...
    let (mut bus, cpu) = frame(&[0x6001, 0xbf40, 0xe850, 0x3f00, RETURN]);
    let initial = [None, Some(BUFFER)];
    bus.exclusive = initial;
    let done = call(&mut bus, &cpu, CODE, 4).unwrap();
    assert_eq!(done.exclusives, [Some(BUFFER), Some(BUFFER)]);
    assert!(done.sev);
    assert_eq!(done.cpu.r[3], cpu.r[1]);
    for last in [0xbf20, 0xbf30, 0xdf00, 0xe7fe, 0xbe00, 0xb081] {
        bus.write16(CODE + 8, last);
        bus.write16(CODE + 10, RETURN);
        let failure = call(&mut bus, &cpu, CODE, 10).err().unwrap();
        match last {
            0xe7fe => assert_eq!(failure, Error::Limit(CODE + 8)),
            0xbe00 => assert!(matches!(failure, Error::Stopped(Stop::Breakpoint { .. }))),
            0xb081 => assert_eq!(failure, Error::InvalidStack(STACK - 4)),
            _ => assert_eq!(failure, Error::NeedsScheduler(CODE + 8)),
        }
        assert_eq!(bus.peek32(BUFFER), 0);
        assert_eq!(bus.exclusive, initial);
        assert!(!bus.sev && bus.probe.is_none());
    }
}

#[test]
fn rejects_unknown_devices_sample_commands_and_straddling_ram() {
    let (mut bus, mut cpu) = frame(&[0x6001, RETURN]);
    for a in [0x4000_4100, 0x4110_00e4, 0x6000, REPLAY_BASE] {
        cpu.r[0] = a;
        cpu.r[1] = 1 << 25;
        assert_eq!(
            call(&mut bus, &cpu, CODE, 2).err(),
            Some(Error::Peripheral {
                address: a,
                size: 4,
                write: true
            })
        );
    }
    assert_eq!(bus.io.seen().count(), 0);
    assert_eq!(bus.io.stored(0x4002_6218), 0);
    cpu.r[0] = 0x200f_fffe;
    for op in [0x6001, 0x6801] {
        bus.write16(CODE, op);
        assert_eq!(
            call(&mut bus, &cpu, CODE, 2).err(),
            Some(Error::CrossesRegion(cpu.r[0]))
        );
    }
    assert_eq!(bus.peek32(0x6000_0000), 0);
}

#[test]
fn shadow_gpio_and_bit_band_aliases_cannot_change_the_live_board() {
    const GPIO: u32 = 0x4002_6218;
    // strb r1,[r0,#2]; ldr r3,[r0]; bx lr
    let (mut bus, mut cpu) = frame(&[0x7081, 0x6803, RETURN]);
    cpu.r[0] = GPIO;
    bus.io.store(GPIO, 4, 0x1234);
    let done = call(&mut bus, &cpu, CODE, 3).unwrap();
    assert_eq!(
        done.devices,
        vec![
            DeviceAccess::Write(GPIO + 2, 1, 0x44),
            DeviceAccess::Read(GPIO, 4, 0x0044_1234),
        ]
    );
    assert_eq!(done.cpu.r[3], 0x0044_1234);
    assert_eq!(bus.io.stored(GPIO), 0x1234);
    bus.write16(CODE, 0x6001);
    cpu.r[0] = 0x4200_0000 + (GPIO - 0x4000_0000) * 32 + 20 * 4;
    cpu.r[1] = 1;
    let done = call(&mut bus, &cpu, CODE, 3).unwrap();
    assert_eq!(done.cpu.r[3], 1);
    assert_eq!(done.devices[1], DeviceAccess::Write(GPIO, 4, 0x0010_1234));
    assert_eq!(bus.io.stored(GPIO), 0x1234);
    assert_eq!(bus.io.seen().count(), 0);
}

#[test]
fn private_reads_are_on_the_clone_and_keep_width() {
    // ldrb r1,[r0]; ldr r2,[r0]; bx lr
    let (mut bus, mut cpu) = frame(&[0x7801, 0x6802, RETURN]);
    cpu.r[0] = 0xe000_e010;
    cpu.syst_ctrl = 0x10007;
    let done = call(&mut bus, &cpu, CODE, 3).unwrap();
    assert_eq!(cpu.syst_ctrl, 0x10007);
    assert_eq!(done.cpu.syst_ctrl, 7);
    assert_eq!(
        done.system,
        vec![
            SystemAccess::Read(cpu.r[0], 1, 0x10007),
            SystemAccess::Read(cpu.r[0], 4, 7),
        ]
    );
}

#[test]
fn candidate_code_and_literal_pool_exist_only_during_replay() {
    let (mut bus, mut cpu) = frame(&[0x6801, RETURN]);
    // ldr r0,[pc,#0]; bx lr; .word 0xdecafbad
    let code = program(&[0x4800, RETURN, 0xfbad, 0xdeca]);
    bus.stage_replay(&code).unwrap();
    assert!(!bus.is_ram(REPLAY_BASE));
    assert_eq!(bus.fetch(REPLAY_BASE).op, Op::Undefined);
    let done = call(&mut bus, &cpu, REPLAY_BASE, 2).unwrap();
    assert_eq!(done.cpu.r[0], 0xdeca_fbad);
    assert!(done.devices.is_empty());
    assert_eq!(bus.fetch(REPLAY_BASE).op, Op::Undefined);
    cpu.r[0] = REPLAY_BASE;
    assert!(matches!(
        call(&mut bus, &cpu, CODE, 2),
        Err(Error::Peripheral { .. })
    ));
    // The same virtual address may be recompiled with a different instruction.
    bus.stage_replay(&program(&[0x2042, RETURN])).unwrap();
    assert_eq!(call(&mut bus, &cpu, REPLAY_BASE, 2).unwrap().cpu.r[0], 0x42);
    bus.stage_replay(&program(&[0x6001, RETURN])).unwrap();
    assert!(matches!(
        call(&mut bus, &cpu, REPLAY_BASE, 2),
        Err(Error::Peripheral { write: true, .. })
    ));
}

#[test]
fn private_code_slots_do_not_alias_each_other_or_the_feature_page() {
    use crate::bus::LAB_PAGE;
    let (mut bus, cpu) = frame(&[RETURN]);
    bus.mount_lab_page().unwrap();
    bus.write32(LAB_PAGE.start, 0xfedc_ba98);
    let code = program(&[0x4800, RETURN, 0x7654, 0x3210]);
    for base in [NEAR_BASE + 4, LAB_PAGE.start, CODE, REPLAY_BASE - 4] {
        assert!(bus.stage_replay_at(base, &code).is_err());
    }
    for (active, inactive) in [(NEAR_BASE, REPLAY_BASE), (REPLAY_BASE, NEAR_BASE)] {
        bus.stage_replay_at(active, &code).unwrap();
        assert!(!bus.is_ram(active));
        assert_eq!(bus.fetch(active).op, Op::Undefined);
        assert_eq!(bus.fetch(inactive).op, Op::Undefined);
        assert_eq!(
            call(&mut bus, &cpu, active, 2).unwrap().cpu.r[0],
            0x3210_7654
        );
        assert!(matches!(
            call(&mut bus, &cpu, inactive, 2),
            Err(Error::InvalidEntry(a)) if a == inactive
        ));
        bus.enable_source().unwrap();
        assert_eq!(bus.read32(active + 4), 0x3210_7654);
        assert_eq!(bus.fetch(inactive).op, Op::Undefined);
        assert_eq!(bus.read32(LAB_PAGE.start), 0xfedc_ba98);
        assert_eq!(bus.source_error(), None);
        bus.write32(active + 4, 0);
        assert_eq!(bus.source_error(), Some(active + 4));
        assert_eq!(bus.read32(active + 4), 0x3210_7654);
    }
}

#[test]
fn exception_return_restores_the_hardware_frame_on_the_clone() {
    let (mut bus, mut cpu) = frame(&[0x6001, RETURN]);
    cpu.ipsr = 19;
    cpu.r[14] = 0xffff_ffe9;
    bus.write32(STACK, 0x1357);
    bus.write32(STACK + 0x18, CODE + 0x100);
    bus.write32(STACK + 0x1c, 1 << 24);
    bus.write32(STACK + 0x20, 0x7654_3210);
    let done = call(&mut bus, &cpu, CODE, 2).unwrap();
    assert_eq!(done.exception_return, Some(0xffff_ffe9));
    assert_eq!(done.cpu.r[13], STACK + 0x68);
    assert_eq!(done.cpu.ipsr, 0);
    assert_eq!(done.cpu.r[0], 0x1357);
    assert_eq!(done.cpu.s[0], 0x7654_3210);
    assert_eq!(done.cpu.pc, CODE + 0x100);
    assert_eq!(cpu.ipsr, 19);
    assert_eq!(bus.peek32(BUFFER), 0);
    cpu.ipsr = 0;
    assert_eq!(
        call(&mut bus, &cpu, CODE, 2).err(),
        Some(Error::InvalidReturn(cpu.r[14]))
    );
}

#[test]
fn frozen_envelope_matches_device_reads_without_settling_live_state() {
    let (mut bus, mut cpu) = frame(&[0x6801, RETURN]);
    let a = 0x414a_0000;
    cpu.r[0] = a;
    // One four-millisecond ramp. Compare halfway, then after completion.
    bus.write32(a + 8, 2 << 26); // rate 0 selects RAMP_MS[0] = 4
    bus.write32(a + 12, 1.0f32.to_bits());
    let cycles = bus.io.dsp.cycles_per_sample;
    let writes = bus.io.dsp.writes;
    for sample in [1, 192, 384] {
        let last = bus.io.dsp.sample;
        bus.io.now = sample * cycles;
        for offset in [8, 0] {
            cpu.r[0] = a + offset;
            let done = call(&mut bus, &cpu, CODE, 2).unwrap();
            if offset == 8 {
                assert_eq!(bus.io.dsp.sample, last);
            } else {
                assert_eq!(done.cpu.r[1], (sample as f32 / 384.0).to_bits());
            }
            assert_eq!(done.cpu.r[1], bus.read32(cpu.r[0]));
        }
    }
    assert_eq!(bus.io.dsp.writes, writes);
    bus.load(CODE, &program(&[0x60c1, 0x6801, RETURN])); // write target, read value
    let done = call(&mut bus, &cpu, CODE, 3).unwrap();
    assert_eq!(done.cpu.r[1], cpu.r[1]);
    assert_eq!(bus.io.dsp.writes, writes);
    assert_eq!(bus.read32(a + 12), 1.0f32.to_bits());
}

#[test]
fn a_frozen_ram_poll_is_inconclusive_and_a_ready_poll_runs_to_return() {
    // ldr r2,[r0,#8]; tst r2,r1; beq -8; bx lr
    let (mut bus, mut cpu) = frame(&[0x6882, 0x420a, 0xd0fc, RETURN]);
    cpu.r[1] = 4;
    assert_eq!(
        call(&mut bus, &cpu, CODE, 5).err(),
        Some(Error::NeedsScheduler(CODE))
    );
    bus.write32(BUFFER + 8, 0xa5);
    let done = call(&mut bus, &cpu, CODE, 5).unwrap();
    assert_eq!((done.instructions, done.cpu.r[2]), (4, 0xa5));
    // Moving the base forward must not be classified as a stationary poll.
    // ldr r0,[r0]; tst r0,r1; beq -8; bx lr
    bus.write16(CODE, 0x6800);
    bus.write16(CODE + 2, 0x4208);
    bus.write32(BUFFER, BUFFER + 8);
    let done = call(&mut bus, &cpu, CODE, 8).unwrap();
    assert_eq!((done.instructions, done.cpu.r[0]), (7, 0xa5));
}

#[test]
fn probe_uses_one_private_cell_across_dsp_views_and_rejects_future_waits() {
    // str r1,[r0]; ldr r3,[r2]; bx lr
    let (mut bus, mut cpu) = frame(&[0x6001, 0x6813, RETURN]);
    cpu.r[0] = 0x4111_4200;
    cpu.r[1] = 0.5f32.to_bits();
    cpu.r[2] = 0x4111_5200;
    let done = call(&mut bus, &cpu, CODE, 3).unwrap();
    assert_eq!(done.cpu.r[3], 0x4000_0000);
    assert_eq!(bus.read32(cpu.r[2]), 0);
    cpu.r[0] = 0x419a_000c;
    cpu.r[1] = 0x3380_0000;
    cpu.r[2] = 0x4110_0334;
    bus.write32(cpu.r[0] - 4, 0x2500_0000);
    assert_eq!(call(&mut bus, &cpu, CODE, 3).unwrap().cpu.r[3], 0);
    assert_eq!(bus.io.dsp.writes, 1);
    assert_eq!(bus.io.dsp.next_event(), u64::MAX);
    assert_eq!(bus.read32(cpu.r[0]), 0);
}

#[test]
fn nested_calls_use_the_original_lr_and_undo_side_effects() {
    // The staged function calls r3 with BLX. Without linking it sees
    // the live callee, with linking it sees the staged store and addition.
    let (mut bus, mut cpu) = frame(&[0x3001, RETURN]);
    cpu.r[3] = CODE | 1;
    let code = program(&[0xb510, 0x4798, 0xbd10, 0x6001, 0x3007, RETURN]);
    bus.stage_replay(&code).unwrap();
    let unlinked = call(&mut bus, &cpu, REPLAY_BASE, 10).unwrap();
    assert_eq!(unlinked.cpu.r[0], BUFFER + 1);
    assert_eq!(unlinked.calls, [CODE]);
    assert!(unlinked.redirected.is_empty());
    let mut links = BTreeMap::from([(CODE, REPLAY_BASE + 6)]);
    let linked = call_linked(&mut bus, &cpu, REPLAY_BASE, 10, &links).unwrap();
    assert_eq!(linked.redirected, [CODE]);
    assert_eq!(linked.cpu.r[0], BUFFER + 7);
    assert_eq!(linked.cpu.r[13], STACK);
    assert_eq!(linked.cpu.pc, RET & !1);
    assert_eq!(linked.changes.len(), 4);
    assert_eq!(bus.peek32(BUFFER), 0);
    assert!(matches!(
        call_linked(&mut bus, &cpu, CODE, 10, &links),
        Err(Error::InvalidEntry(CODE))
    ));
    for dest in [CODE, REPLAY_BASE | 1, REPLAY_BASE + code.len() as u32] {
        links.insert(CODE, dest);
        assert_eq!(
            call_linked(&mut bus, &cpu, REPLAY_BASE, 10, &links).err(),
            Some(Error::InvalidEntry(dest))
        );
        assert_eq!(bus.peek32(STACK - 4), 0);
        assert!(bus.probe.is_none());
    }
    // Tail branch without link doesn't change return state.
    bus.stage_replay(&program(&[0x4718, 0x3008, RETURN]))
        .unwrap();
    links.insert(CODE, REPLAY_BASE + 2);
    let tail = call_linked(&mut bus, &cpu, REPLAY_BASE, 3, &links).unwrap();
    assert_eq!(tail.cpu.r[0], BUFFER + 8);
    assert_eq!(tail.cpu.r[14], RET);
    assert_eq!(tail.stack_bytes, 0);
}

#[test]
fn imported_bl_preserves_the_return_site_and_leaves_other_users_of_the_thunk_alone() {
    let (mut bus, mut cpu) = frame(&[0xf000, 0xf802, RETURN, 0xbf00, RETURN]);
    // Two BLs share the thunk at +8. Its Thumb target is 60001009.
    let code = program(&[
        0xf000, 0xf802, 0xf000, 0xf800, 0xf241, 0x0c09, 0xf2c6, 0x0c00, 0x4760,
    ]);
    let (site, thunk, target) = (REPLAY_BASE, REPLAY_BASE + 8, CODE + 8);
    bus.stage_replay(&code).unwrap();
    assert!(bus.resolve_source_bl(site, thunk, CODE, target).is_err());
    bus.enable_source().unwrap();
    assert!(
        !bus.resolve_source_bl(site + 4, thunk, CODE + 4, target)
            .unwrap()
    );
    assert!(bus.resolve_source_bl(site, thunk, CODE, target).unwrap());
    assert_eq!(bus.read32(site), 0xf802_f000);
    assert_eq!(bus.fetch(site + 4).imm, thunk);
    cpu.pc = site;
    cpu.r[12] = 0xdead_cafe;
    let before = cpu.cycles;
    cpu.step(&mut bus);
    assert_eq!(
        (cpu.pc, cpu.r[14], cpu.r[12]),
        (target, site + 5, 0xdead_cafe)
    );
    assert_eq!(cpu.cycles, before + 1);
    cpu.step(&mut bus);
    assert_eq!(cpu.pc, site + 4);
    for _ in 0..4 {
        cpu.step(&mut bus);
    }
    assert_eq!(
        (cpu.pc, cpu.r[14], cpu.r[12]),
        (target, site + 9, target | 1)
    );
    assert_eq!(cpu.cycles, before + 6);
    bus.stage_replay(&code).unwrap();
    bus.enable_source().unwrap();
    assert_eq!(bus.fetch(site).imm, thunk);
}

#[test]
fn direct_import_rejects_stale_relocations_and_different_instructions() {
    let (mut bus, _) = frame(&[0xf000, 0xf802, RETURN, 0xbf00, RETURN]);
    let (site, thunk, target) = (REPLAY_BASE, REPLAY_BASE + 8, CODE + 8);
    for (index, corrupt) in [
        (0, 0xbf00),
        (4, 0xf240),
        (5, 0x0b09),
        (7, 0x0c01),
        (8, 0x4768),
    ] {
        let mut code = [
            0xf000, 0xf802, 0xbf00, 0xbf00, 0xf241, 0x0c09, 0xf2c6, 0x0c00, 0x4760,
        ];
        code[index] = corrupt;
        bus.stage_replay(&program(&code)).unwrap();
        bus.enable_source().unwrap();
        assert!(bus.resolve_source_bl(site, thunk, CODE, target).is_err());
        assert_ne!(bus.fetch(site).imm, target);
    }
    assert!(
        bus.resolve_source_bl(site + 1, thunk, CODE, target)
            .is_err()
    );
    assert!(
        bus.resolve_source_bl(site, u32::MAX - 1, CODE, target)
            .is_err()
    );
    assert!(
        bus.resolve_source_bl(site, thunk, CODE, 0x4000_0000)
            .is_err()
    );
}

#[test]
fn integrated_code_requires_explicit_enable_and_stays_read_only() {
    let (mut bus, mut cpu) = frame(&[0x6801, RETURN]);
    assert!(bus.enable_source().is_err());
    assert!(bus.stage_replay(&[]).is_err());
    assert!(bus.stage_replay(&vec![0; IMAGE_LIMIT + 1]).is_err());
    bus.stage_replay(&program(&[0x4800, RETURN, 0x1234, 0x5678]))
        .unwrap();
    assert_eq!(bus.fetch(REPLAY_BASE).op, Op::Undefined);
    bus.enable_source().unwrap();
    cpu.pc = REPLAY_BASE;
    cpu.step(&mut bus);
    cpu.step(&mut bus);
    assert_eq!((cpu.pc, cpu.r[0]), (RET & !1, 0x5678_1234));
    assert_eq!(bus.source_error(), None);
    // The stock side of a probe still cannot see the live source page.
    cpu.r[0] = REPLAY_BASE;
    assert!(matches!(
        call(&mut bus, &cpu, CODE, 2),
        Err(Error::Peripheral { .. })
    ));
    bus.write8(REPLAY_BASE + 4, 0);
    assert_eq!(bus.read32(REPLAY_BASE + 4), 0x5678_1234);
    assert_eq!(bus.read32(REPLAY_BASE + 6), 0);
    assert_eq!(bus.source_error(), Some(REPLAY_BASE + 4));
    bus.stage_replay(&program(&[RETURN])).unwrap();
    assert_eq!(bus.source_error(), None);
    assert_eq!(bus.fetch(REPLAY_BASE).op, Op::Undefined);
    bus.enable_source().unwrap();
    assert_eq!(bus.read32(REPLAY_BASE), 0);
    assert_eq!(bus.source_error(), Some(REPLAY_BASE));
}

#[test]
fn only_the_extra_lab_page_can_be_mounted_and_watched() {
    use crate::bus::LAB_PAGE;
    let (mut bus, mut cpu) = frame(&[0x6001, RETURN]);
    let base = LAB_PAGE.start;
    assert!(!bus.is_ram(base) && !bus.is_ram(LAB_PAGE.end - 1));
    bus.mount_lab_page().unwrap();
    assert!(bus.mount_lab_page().is_err());
    assert!(bus.is_ram(base) && bus.is_ram(LAB_PAGE.end - 1));
    assert!(!bus.is_ram(base - 1));
    assert_eq!(bus.slice(base, LAB_PAGE.len()), vec![0; LAB_PAGE.len()]);
    bus.load(base, &program(&[RETURN]));
    bus.watch = Some(Box::new(Watch::new(LAB_PAGE)));
    bus.who = (0, base);
    assert_eq!(bus.fetch(base).len, 2);
    bus.write8(LAB_PAGE.end - 1, 42);
    assert_eq!(bus.read8(LAB_PAGE.end - 1), 42);
    // Host peeks and both execution and rollback on the cloned CPU are invisible.
    cpu.r[0] = base + 8;
    let _ = bus.peek32(base + 8);
    call(&mut bus, &cpu, CODE, 2).unwrap();
    assert_eq!(bus.peek32(base + 8), 0);
    let watch = bus.watch.as_ref().unwrap();
    assert_eq!((watch.reads, watch.writes, watch.fetches), (1, 1, 1));
    assert_eq!(watch.bounds, Some(LAB_PAGE));
    assert!(watch.outside.is_none());
    bus.who = (1, base);
    bus.read16(base);
    assert_eq!(bus.watch.as_ref().unwrap().outside.unwrap().core, 1);
    let mut partial = Watch::new(BUFFER + 2..BUFFER + 7);
    partial.observe((0, CODE), BUFFER, 2, Access::Read);
    partial.observe((0, CODE), BUFFER, 4, Access::Write);
    partial.observe((0, CODE), BUFFER + 7, 1, Access::Read);
    assert_eq!((partial.reads, partial.writes), (0, 1));
    assert_eq!(partial.outside.unwrap().pc, CODE);
}

#[test]
fn serial_reads_advance_only_the_snapshot_and_output_stays_silent() {
    use crate::io::{LCD_CHANNEL, MIDI_CHANNEL, serial};
    let (mut bus, mut cpu) = frame(&[0x7801, 0x7802, 0x7001, RETURN]);
    cpu.r[0] = serial::base(MIDI_CHANNEL) + 8;
    bus.io.serial[MIDI_CHANNEL].rx.extend([0xf8, 0xfc]);
    for _ in 0..2 {
        let done = call(&mut bus, &cpu, CODE, 4).unwrap();
        assert_eq!(&done.cpu.r[1..3], &[0xf8, 0xfc]);
        assert_eq!(done.devices.len(), 3);
        assert_eq!(bus.io.serial[MIDI_CHANNEL].rx.len(), 2);
        assert!(bus.io.sent[MIDI_CHANNEL].is_empty());
        assert_eq!(bus.io.serial[MIDI_CHANNEL].next_event(), u64::MAX);
    }
    cpu.r[0] = serial::base(LCD_CHANNEL) + 8;
    assert!(matches!(
        call(&mut bus, &cpu, CODE, 4),
        Err(Error::Peripheral { write: true, .. })
    ));
}

#[test]
fn lcd_byte_wait_can_use_a_private_clock_without_touching_the_display() {
    // STR r1,[r0,#8] / LDR r3,[r0,#4] / LSLS r3,r3,#23 / BPL -8, which waits for the "empty" bit.
    use crate::io::{LCD_CHANNEL, serial};
    let (mut bus, mut cpu) = frame(&[0x6081, 0x6843, 0x05db, 0xd5fc, RETURN]);
    cpu.r[0] = serial::base(LCD_CHANNEL);
    cpu.r[1] = b'A' as u32;
    bus.io.lcd_log = Some(Vec::new());
    bus.io.store(0x4002_6218, 4, 1 << 29);
    bus.io.serial[LCD_CHANNEL].baud = 4;
    assert!(matches!(
        call(&mut bus, &cpu, CODE, 140),
        Err(Error::Peripheral { .. })
    ));
    assert_eq!(
        call_with_lcd_clock(&mut bus, &cpu, CODE, 23, None).err(),
        Some(Error::Limit(CODE + 4))
    );
    let done = call_with_lcd_clock(&mut bus, &cpu, CODE, 140, None).unwrap();
    assert_eq!(done.instructions, 104);
    assert_eq!(
        done.devices[0],
        DeviceAccess::Write(cpu.r[0] + 8, 4, cpu.r[1])
    );
    assert_eq!(done.devices[1], DeviceAccess::Read(cpu.r[0] + 4, 4, 0x200));
    assert_eq!(
        done.devices.last(),
        Some(&DeviceAccess::Read(cpu.r[0] + 4, 4, 0x300))
    );
    assert_eq!((bus.io.lcd.commands, bus.io.lcd.writes), (0, 0));
    assert_eq!(bus.io.lcd_log.as_deref(), Some([].as_slice()));
    assert_eq!(bus.io.serial[LCD_CHANNEL].next_event(), u64::MAX);
    assert_eq!(bus.io.serial[LCD_CHANNEL].sent_total, 0);
}

#[test]
fn ordered_timer_dma_and_panel_writes_are_confined_to_the_probe() {
    let (mut bus, mut cpu) = frame(&[0x6001, 0x6802, RETURN]);
    for a in [
        crate::io::tempo::BASE,
        0x4003_1100,
        0x4002_6208,
        0x4000_51e4,
        0x4001_00b4,
        0x4002_6008,
        0x4005_5054,
        0x4000_1000,
    ] {
        cpu.r[0] = a;
        let done = call(&mut bus, &cpu, CODE, 3).unwrap();
        assert_eq!(done.cpu.r[2], cpu.r[1]);
        assert_eq!(
            done.devices,
            [
                DeviceAccess::Write(a, 4, cpu.r[1]),
                DeviceAccess::Read(a, 4, cpu.r[1])
            ]
        );
        assert_eq!(bus.read32(a), 0);
    }
    cpu.r[0] = 0x4003_1110;
    cpu.r[1] = 1;
    assert!(matches!(
        call(&mut bus, &cpu, CODE, 3),
        Err(Error::Peripheral { write: false, .. })
    ));
    assert_eq!(bus.io.pl080.start, 0);
    assert_eq!(bus.io.pl080.transfers, 0);
    assert_eq!(bus.io.tempo.ticks, 0);
}

#[test]
fn a_private_panel_reset_and_dma_setup_cannot_wake_or_write_the_live_board() {
    let (mut bus, mut cpu) = frame(&[0x6001, 0x6802, RETURN]);
    let panel = 0x4002_6218;
    cpu.r[0] = panel;
    cpu.r[1] = 1 << 25;
    let no_greeting = bus.io.panel.next_event();
    let done = call(&mut bus, &cpu, CODE, 3).unwrap();
    assert_eq!(done.cpu.r[2], 1 << 25);
    assert_eq!(bus.io.panel.next_event(), no_greeting);
    assert_eq!(bus.io.stored(panel), 0);
    bus.io.panel.reset(false, 4000);
    let greeting = bus.io.panel.next_event();
    assert_ne!(no_greeting, greeting);
    bus.io.store(panel, 4, 1 << 25);
    cpu.r[1] = 0;
    let done = call(&mut bus, &cpu, CODE, 3).unwrap();
    assert_eq!(done.cpu.r[2], 0);
    assert_eq!(bus.io.panel.next_event(), greeting);
    assert_eq!(bus.io.stored(panel), 1 << 25);

    // Only cloned channel registers may change. Never start a copy.
    cpu.r[0] = 0x4000_1040;
    cpu.r[1] = 0xffff_0000;
    assert!(matches!(
        call(&mut bus, &cpu, CODE, 3),
        Err(Error::Peripheral {
            address: 0x4000_1040,
            write: true,
            ..
        })
    ));
    assert_eq!(bus.io.dma[0].read(0x40), 0);
}

#[test]
fn priority_width_is_consistent_for_masks_and_priorities() {
    use crate::cpu::PriorityBits;
    let mut cpu = Cpu::new(0);
    assert_eq!(cpu.priority_bits, PriorityBits::Four);
    for (bits, expected) in [(PriorityBits::Four, 0xf0), (PriorityBits::Five, 0xf8)] {
        cpu.priority_bits = bits;
        cpu.write_special(17, 0, 0xff);
        assert_eq!(cpu.read_special(17), expected);
        cpu.write_special(18, 0, 0x68);
        assert_eq!(cpu.read_special(17), 0x68 & expected);
        cpu.write_special(18, 0, 0xf8);
        assert_eq!(cpu.read_special(17), 0x68 & expected);
        cpu.write_special(17, 0, 8);
        assert_eq!(cpu.read_special(17), 8 & expected);
        for addr in [0xe000_e400, 0xe000_ed20] {
            cpu.private_write(addr, 4, 0xffff_ffff);
            assert_eq!(cpu.private_read(addr), expected * 0x0101_0101);
            cpu.private_write(addr + 2, 1, 0x08);
            assert_eq!(
                cpu.private_read(addr),
                expected * 0x0100_0101 | (8 & expected) << 16
            );
        }
    }
}

#[test]
fn grouping_masks_both_lowest_priorities_during_idle() {
    use crate::cpu::{EXC_SYSTICK, PriorityBits};
    let (mut bus, interrupted) = frame(&[RETURN]);
    bus.write32(STACK - 0x100 + 4 * EXC_SYSTICK as u32, RET);
    for bits in [PriorityBits::Four, PriorityBits::Five] {
        // Reset grouping separates f0 from f8 on the five-bit model.
        // With PRIGROUP=3 the low nibble is
        // ignored for preemption even if the hardware stores bit 3.
        for (group, priority, wakes) in [
            (0, 0xf0, bits == PriorityBits::Five),
            (3, 0xf0, false),
            (3, 0xf8, false),
            (3, 0x60, true),
        ] {
            let mut cpu = interrupted.clone();
            cpu.priority_bits = bits;
            cpu.vtor = STACK - 0x100;
            cpu.private_write(0xe000_ed0c, 4, 0x05fa_0000 | group << 8);
            cpu.private_write(0xe000_ed23, 1, priority);
            cpu.write_special(17, 0, 0xf8);
            cpu.sleeping = true;
            cpu.set_pending(EXC_SYSTICK);
            cpu.service(&mut bus);
            assert_eq!(cpu.sleeping, !wakes);
            assert_eq!(cpu.ipsr == EXC_SYSTICK, wakes);
            assert_eq!(cpu.is_pending(EXC_SYSTICK), !wakes);
        }
    }
}

#[test]
fn fifth_bit_breaks_a_pending_tie_without_preempting_the_same_group() {
    use crate::cpu::{EXC_PENDSV, EXC_SYSTICK, PriorityBits};
    let (mut bus, interrupted) = frame(&[RETURN]);
    for exception in [EXC_PENDSV, EXC_SYSTICK] {
        bus.write32(STACK - 0x100 + 4 * exception as u32, RET);
    }
    for bits in [PriorityBits::Four, PriorityBits::Five] {
        let mut pending = interrupted.clone();
        pending.priority_bits = bits;
        pending.vtor = STACK - 0x100;
        pending.private_write(0xe000_ed0c, 4, 0x05fa_0300);
        // Synthetic competitors in one group. PendSV wins the tie by
        // exception number if the implementation discards bit 3.
        pending.private_write(0xe000_ed22, 1, 0x68);
        pending.private_write(0xe000_ed23, 1, 0x60);
        pending.set_pending(EXC_PENDSV);
        let mut active = pending.clone();
        pending.set_pending(EXC_SYSTICK);
        pending.service(&mut bus);
        assert_eq!(
            pending.ipsr,
            if bits == PriorityBits::Four {
                EXC_PENDSV
            } else {
                EXC_SYSTICK
            }
        );

        active.service(&mut bus);
        assert_eq!(active.ipsr, EXC_PENDSV);
        active.set_pending(EXC_SYSTICK);
        active.service(&mut bus);
        assert_eq!(active.ipsr, EXC_PENDSV);
        assert!(active.is_pending(EXC_SYSTICK));
    }
}

#[test]
fn waiting_for_a_future_tick_requires_the_scheduler_only_on_a_taken_loop() {
    // ldr r3,[r5]; cmp r3,r2; blo back; bx lr
    let (mut bus, mut cpu) = frame(&[0x682b, 0x4293, 0xd3fc, RETURN]);
    cpu.r[5] = BUFFER;
    cpu.r[2] = 37;
    bus.write32(BUFFER, 36);
    assert_eq!(
        call(&mut bus, &cpu, CODE, 5).err(),
        Some(Error::NeedsScheduler(CODE))
    );
    for now in [37, 38, u32::MAX] {
        bus.write32(BUFFER, now);
        let done = call(&mut bus, &cpu, CODE, 5).unwrap();
        assert_eq!((done.cpu.r[3], done.instructions), (now, 4));
    }
}

#[test]
fn a_guide_can_allow_a_return_to_another_frame() {
    let (mut bus, mut cpu) = frame(&[0x4700]); // bx r0, with the other EXC_RETURN
    const OTHER: u32 = BUFFER + 0x100;
    (cpu.ipsr, cpu.r[14], cpu.r[0], cpu.other_sp) = (20, 0xffff_fff9, 0xffff_fffd, OTHER);
    bus.write32(OTHER + 24, RET - 1);
    bus.write32(OTHER + 28, 1 << 24);
    let refused = Some(Error::InvalidReturn(0xffff_fffd));
    assert_eq!(call(&mut bus, &cpu, CODE, 1).err(), refused);
    let guide = |switched| Guide { waits: |_, _, _| false, switched };
    bus.guide = Some(guide(|_, before, after, token, psp| {
        assert_eq!((before.ipsr, after.ipsr, token), (20, 0, 0xffff_fffd));
        assert_eq!((psp, after.psp()), (OTHER, OTHER + 32));
        true
    }));
    let done = call(&mut bus, &cpu, CODE, 1).unwrap();
    assert_eq!((done.exception_return, done.cpu.pc), (Some(0xffff_fffd), RET - 1));
    bus.guide = Some(guide(|_, _, _, _, _| false));
    assert_eq!(call(&mut bus, &cpu, CODE, 1).err(), refused);
}

#[test]
fn a_guide_can_stop_a_call_that_needs_the_scheduler_and_starts_afresh_each_time() {
    // adds r1,#1; adds r1,#1; bx lr
    let (mut bus, cpu) = frame(&[0x3101, 0x3101, RETURN]);
    // Stops at the second of the additions, and only having seen the first.
    fn waits(_: &Bus, cpu: &Cpu, kept: &mut Option<u32>) -> bool {
        kept.replace(cpu.pc) == Some(CODE) && cpu.pc == CODE + 2
    }
    bus.guide = Some(Guide { waits, switched: |_, _, _, _, _| false });
    for _ in 0..2 {
        assert_eq!(call(&mut bus, &cpu, CODE, 9).err(), Some(Error::NeedsScheduler(CODE + 2)));
    }
    assert!(call(&mut bus, &cpu, CODE + 2, 9).is_ok());
}
