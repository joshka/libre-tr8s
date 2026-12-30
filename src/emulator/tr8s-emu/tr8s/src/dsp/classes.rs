//! Instruction classes: one letter per body word, up to the last transfer.
//!
//! A and B are the two arithmetic units, M a multiply-accumulate and N its second word, C a
//! condition, jump or address-register word, T a transfer. Slot and immediate words follow.

/// From roland-plugout-reveng, measured on a SYSTEM-8 and a SYSTEM-1 (see LICENSE-roland-plugout-reveng).
pub const MEASURED: &[(u16, &str)] = &[
    (0x000, ""), (0x040, "MN"), (0x048, "A"), (0x050, "B"), (0x058, "C"), (0x060, "T"),
    (0x080, "MMNN"), (0x088, "MAN"), (0x090, "MBN"), (0x098, "MCN"), (0x0a0, "MT"), (0x0a8, "AA"),
    (0x0b0, "AB"), (0x0b8, "AC"), (0x0c0, "AT"), (0x0c8, "BB"), (0x0d8, "BT"), (0x0e0, "CC"),
    (0x0e8, "CT"), (0x0f0, "TT"), (0x100, "MMBNN"), (0x110, "MMT"),
    (0x118, "MABN"), (0x128, "MAT"), (0x130, "MBBN"), (0x140, "MBT"),
    (0x148, "MCCN"), (0x158, "MTT"), (0x160, "AAB"), (0x168, "AAC"), (0x170, "AAT"),
    (0x178, "ABB"), (0x180, "ABC"), (0x188, "ABT"), (0x190, "ACC"), (0x198, "ACT"),
    (0x1a0, "ATT"), (0x1b0, "BBC"), (0x1b8, "BBT"), (0x1d0, "BTT"), (0x1d8, "CCC"),
    (0x1e8, "CTT"), (0x1f0, "TTT"), (0x208, "MMACNN"), (0x220, "MMBT"), (0x238, "MMTT"),
    (0x240, "MAACN"), (0x248, "MABBN"), (0x250, "MABCN"), (0x258, "MABT"), (0x268, "MACT"),
    (0x270, "MATT"), (0x288, "MBBT"), (0x2a0, "MBTT"), (0x2b8, "MCTT"), (0x2c0, "MTTT"),
    (0x2c8, "AAAC"), (0x2d0, "AABB"), (0x2e0, "AABT"), (0x2e8, "AACC"),
    (0x2f0, "AACT"), (0x2f8, "AATT"), (0x310, "ABBT"), (0x320, "ABCT"),
    (0x328, "ABTT"), (0x340, "ACTT"), (0x348, "ATTT"), (0x378, "BBTT"), (0x388, "BCCT"),
    (0x398, "BTTT"), (0x3b8, "CTTT"), (0x3c0, "TTTT"), (0x458, "MMBTT"), (0x45a, "MMBTTT"),
    (0x478, "MMTTT"), (0x47a, "MMTTTT"), (0x482, "MAABCT"), (0x490, "MAACT"), (0x4a8, "MABBT"),
    (0x4aa, "MABBTT"), (0x4b4, "MABCCTT"), (0x4b8, "MABCT"), (0x4ba, "MABCTT"), (0x4c0, "MABTT"),
    (0x4c2, "MABTTT"), (0x4c4, "MABTTTT"), (0x4da, "MACTTT"), (0x4e0, "MATTT"), (0x4e2, "MATTTT"),
    (0x510, "MBBTT"), (0x512, "MBBTTT"), (0x514, "MBBTTTT"), (0x530, "MBTTT"), (0x550, "MCTTT"),
    (0x558, "MTTTT"), (0x55a, "MTTTTT"), (0x566, "AAABCTTT"), (0x568, "AAACC"), (0x56a, "AAACCT"),
    (0x570, "AAACT"), (0x572, "AAACTT"), (0x574, "AAACTTT"), (0x584, "AABBCTT"),
    (0x586, "AABBCTTT"), (0x588, "AABBT"), (0x592, "AABCCT"), (0x598, "AABCT"),
    (0x59a, "AABCTT"), (0x59c, "AABCTTT"), (0x59e, "AABCTTTT"), (0x5a0, "AABTT"),
    (0x5a2, "AABTTT"), (0x5a4, "AABTTTT"), (0x5a6, "AABTTTTT"), (0x5b0, "AACCT"),
    (0x5b8, "AACTT"), (0x5c0, "AATTT"), (0x5c2, "AATTTT"), (0x5c4, "AATTTTT"), (0x5ec, "ABBCTTT"),
    (0x5ee, "ABBCTTTT"), (0x5f0, "ABBTT"), (0x5f2, "ABBTTT"), (0x600, "ABCCT"), (0x608, "ABCTT"),
    (0x60a, "ABCTTT"), (0x60c, "ABCTTTT"), (0x610, "ABTTT"), (0x612, "ABTTTT"), (0x630, "ACTTT"),
    (0x632, "ACTTTT"), (0x638, "ATTTT"), (0x63a, "ATTTTT"), (0x6c8, "BBTTT"), (0x6e8, "BCTTT"),
    (0x720, "TTTTT"), (0x722, "TTTTTT"),
];

/// Classes roland-plugout-reveng reads without a condition word. Class numbers list the unit
/// combinations in order (0x118 MAB, 0x120 MAC, 0x128 MAT, 0x130 MBB), which gives these, and in
/// every TR-8S use the word in question is a well-formed condition. Likely.
pub const CORRECTED: &[(u16, &str)] = &[
    (0x108, "MMCNN"), (0x120, "MACN"), (0x2d8, "AABC"), (0x318, "ABCC"), (0x590, "AABCC"),
];

/// Classes only the TR-8S uses. They follow from their neighbours: a class number is a
/// unit combination, plus 2 for each further transfer. Likely, not measured.
pub const INFERRED: &[(u16, &str)] = &[
    (0x0d0, "BC"), (0x138, "MBCN"), (0x1c8, "BCT"), (0x260, "MACCN"), (0x390, "BCTT"), (0x3b0, "CCTT"), (0x444, "MMBBTTT"), (0x484, "MAABCTT"),
    (0x48a, "MAACCT"), (0x4a0, "MABBC"), (0x4b0, "MABBCC"), (0x4d8, "MACTT"), (0x560, "AAABC"), (0x562, "AAABCT"), (0x564, "AAABCTT"), (0x58a, "AABBTT"),
    (0x596, "AABCCTTT"), (0x5ba, "AACTTT"), (0x5bc, "AACTTTT"), (0x5be, "AACTTTTT"),
    (0x5c6, "AATTTTTT"), (0x5e8, "ABBCT"), (0x614, "ABTTTTT"), (0x63c, "ATTTTTT"), (0x6f0, "BTTTT"), (0x718, "CTTTT"),
    (0x71a, "CTTTTT"), (0x724, "TTTTTTT"),
];
