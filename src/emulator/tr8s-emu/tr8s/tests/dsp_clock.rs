use tr8s_emu::machine::{IMAGE_BASE, Machine};

const PULSE: u32 = 0x4111_4004;
const TIMER: u32 = 0x419a_000c;

fn board() -> Machine {
    // A straight line of Thumb NOPs, one retired instruction per cycle.
    let mut board = Machine::new(&[0x00, 0xbf].repeat(8192), vec![]);
    board.cpu[0].r[0] = PULSE;
    board.cpu[0].r[1] = TIMER;
    board.cpu[0].r[2] = 0x3380_0000; // one sample in the DSP timer format
    board.cpu[0].r[3] = 0;
    board.bus.write32(TIMER - 4, 0x2500_0000);
    board.bus.io.dsp.log = Some(Vec::new());
    board
}

fn store(b: &mut Machine, cycle: u64, op: u16) {
    b.bus.write16(IMAGE_BASE + 2 * cycle as u32, op);
}

#[test]
fn stores_on_either_side_of_a_sample_inside_one_quantum() {
    let mut b = board();
    let p = b.bus.io.dsp.cycles_per_sample;
    let mut expected = vec![];
    for i in 1..=3 {
        for c in [i * p - 1, i * p, i * p + 1] {
            store(&mut b, c, 0x6002); // str r2,[r0]
            expected.push((c / p, PULSE, 0x3380_0000));
        }
    }
    b.run(4 * p);
    assert_eq!(b.bus.io.dsp.log.as_ref().unwrap(), &expected);
}

#[test]
fn timer_store_either_shares_the_trigger_sample_or_crosses_into_the_next() {
    for (before, width) in [(46, 1), (45, 2), (0, 1)] {
        let mut b = board();
        let p = b.bus.io.dsp.cycles_per_sample;
        let set = p - before;
        let timer = set + 45;
        let due = (timer / p + 1) * p;
        store(&mut b, set, 0x6002); // str r2,[r0]
        store(&mut b, timer, 0x600a); // str r2,[r1]
        store(&mut b, due + 90, 0x6003); // str r3,[r0]
        // The next quantum can include the expiration. Observe the
        // newly armed deadline immediately after the timer store.
        let mut armed = None;
        b.run_traced(due + 100, |cpu, bus| {
            if cpu.id == 0 && cpu.cycles == timer + 1 {
                armed = Some(bus.io.dsp.next_event());
            }
        });
        assert_eq!(armed, Some(due));
        let log = b.bus.io.dsp.log.as_ref().unwrap();
        assert_eq!(log.len(), 3);
        assert_eq!(log[0], (set / p, PULSE, 0x3380_0000));
        assert_eq!(log[1], (timer / p, TIMER, 0x3380_0000));
        assert_eq!(log[2], (due / p, PULSE, 0));
        assert_eq!(log[2].0 - log[0].0, width);
    }
}

const PEER: u32 = 0x0110_0000;

fn dual_core_board() -> Machine {
    let mut b = board();
    b.bus.load(PEER, &[0x00, 0xbf].repeat(3000));
    b.cpu[1].start(0x2008_2000, PEER);
    b
}

#[test]
fn neither_core_can_see_a_dsp_completion_before_its_deadline() {
    for owner in [0, 1] {
        for other_port in [tr8s_emu::io::tempo::BASE, PULSE] {
            for late in [false, true] {
                let mut b = dual_core_board();
                let bases = [IMAGE_BASE, PEER];
                let write = |b: &mut Machine, id: usize, cycle: u64, op| {
                    b.bus.write16(bases[id] + 2 * cycle as u32, op)
                };
                let p = b.bus.io.dsp.cycles_per_sample;
                // Test a timer pending at quantum start, and one armed
                // within the very quantum that crosses the sample edge.
                let arm = if late { p - 3 } else { 21 };
                b.cpu[owner].r[0] = TIMER;
                b.cpu[owner].r[1] = 0x4110_0334; // DSP 5 envelope completion
                b.cpu[owner].r[2] = 0x3380_0000;
                b.cpu[1 - owner].r[0] = other_port;
                write(&mut b, owner, arm, 0x6002); // str r2,[r0]
                write(&mut b, 1 - owner, p + 20, 0x6003); // str r3,[r0]
                write(&mut b, owner, p - 1, 0x680c); // ldr r4,[r1]
                write(&mut b, owner, p, 0x680d); // ldr r5,[r1]
                b.run(p + 25);
                assert_eq!(b.cpu[owner].r[4], 0, "core {owner} before deadline");
                assert_eq!(b.cpu[owner].r[5], 1, "core {owner} at deadline");
            }
        }
    }
}

#[test]
fn stores_in_different_samples_are_ordered_even_without_a_pending_timer() {
    let mut b = dual_core_board();
    let p = b.bus.io.dsp.cycles_per_sample;
    // Core 0 is normally run first. Its store belongs to a later sample.
    b.cpu[1].r[0] = PULSE;
    b.cpu[1].r[2] = 0x3f80_0000;
    b.bus.write16(PEER + 2 * (p as u32 - 1), 0x6002); // str r2,[r0]
    store(&mut b, p + 1, 0x6003); // str r3,[r0]
    b.run(p + 3);
    // Direct bus accesses after the run use the board clock.
    b.bus.io.now = 3 * p;
    b.bus.write32(PULSE, 0);
    assert_eq!(
        b.bus.io.dsp.log.unwrap(),
        [(0, PULSE, 0x3f80_0000), (1, PULSE, 0), (3, PULSE, 0)]
    );
}
