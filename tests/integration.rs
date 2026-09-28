//! Public-API integration tests for phantom, the CHIP-8 CPU. Programs are
//! loaded as opcodes and executed through `step`, then observed via the public
//! register/memory/display state, the way a front end (renderer, debugger)
//! would drive the core. Opcode behaviour follows the classic CHIP-8 spec.

use phantom::cpu::{FixedRandSource, RandSource};
use phantom::font::{FONT_SET, FONT_START};
use phantom::{Cpu, PROGRAM_START};

fn run(opcodes: &[u16], steps: usize) -> Cpu {
    let mut cpu = Cpu::new();
    cpu.load_program(opcodes);
    for _ in 0..steps {
        cpu.step();
    }
    cpu
}

#[test]
fn program_and_font_are_placed_at_the_canonical_addresses() {
    let mut cpu = Cpu::new();
    cpu.load_program(&[0x00E0, 0x1234]);
    let start = PROGRAM_START as usize;
    // Opcodes land big-endian at 0x200.
    assert_eq!(cpu.memory[start], 0x00);
    assert_eq!(cpu.memory[start + 1], 0xE0);
    assert_eq!(cpu.memory[start + 2], 0x12);
    assert_eq!(cpu.pc, PROGRAM_START);
    // The built-in font is present at FONT_START.
    assert_eq!(cpu.memory[FONT_START], FONT_SET[0]);
    assert_eq!(&cpu.memory[FONT_START..FONT_START + FONT_SET.len()], &FONT_SET[..]);
}

#[test]
fn set_immediate_then_add_immediate() {
    // 6X: V0 = 0x0A ; 7X: V0 += 5
    let cpu = run(&[0x600A, 0x7005], 2);
    assert_eq!(cpu.v[0], 0x0F);
    // Each 2-byte opcode advances the program counter by two.
    assert_eq!(cpu.pc, PROGRAM_START + 4);
    // 7XNN never touches the carry flag.
    assert_eq!(cpu.v[0xF], 0);
}

#[test]
fn add_registers_sets_carry_on_overflow() {
    // V0=0xFF, V1=0x01, V0 += V1 -> wraps to 0 with VF=1.
    let cpu = run(&[0x60FF, 0x6101, 0x8014], 3);
    assert_eq!(cpu.v[0], 0x00);
    assert_eq!(cpu.v[0xF], 1);
    // And no carry when the sum fits.
    let cpu = run(&[0x6001, 0x6102, 0x8014], 3);
    assert_eq!(cpu.v[0], 0x03);
    assert_eq!(cpu.v[0xF], 0);
}

#[test]
fn sub_registers_uses_not_borrow_convention() {
    // 5 - 3 = 2, VF=1 (no borrow).
    let cpu = run(&[0x6005, 0x6103, 0x8015], 3);
    assert_eq!(cpu.v[0], 0x02);
    assert_eq!(cpu.v[0xF], 1);
    // 3 - 5 wraps to 0xFE, VF=0 (borrow occurred).
    let cpu = run(&[0x6003, 0x6105, 0x8015], 3);
    assert_eq!(cpu.v[0], 0xFE);
    assert_eq!(cpu.v[0xF], 0);
}

#[test]
fn shift_right_captures_the_dropped_bit_in_vf() {
    // 0x05 >> 1 = 0x02, low bit (1) lands in VF.
    let cpu = run(&[0x6005, 0x8006], 2);
    assert_eq!(cpu.v[0], 0x02);
    assert_eq!(cpu.v[0xF], 1);
}

#[test]
fn skip_if_equal_advances_over_next_instruction() {
    // V0=0x42; 3X42 should skip the following 6000, leaving V0 untouched.
    let cpu = run(&[0x6042, 0x3042, 0x6000], 2);
    assert_eq!(cpu.v[0], 0x42);
    assert_eq!(cpu.pc, PROGRAM_START + 6); // set + skip(4)
}

#[test]
fn bcd_decomposes_a_byte_into_three_digits() {
    // I = 0x300 ; V0 = 156 ; FX33 writes 1,5,6.
    let cpu = run(&[0xA300, 0x609C, 0xF033], 3);
    assert_eq!(cpu.memory[0x300], 1);
    assert_eq!(cpu.memory[0x301], 5);
    assert_eq!(cpu.memory[0x302], 6);
}

#[test]
fn store_and_load_registers_round_trip_through_memory() {
    // Set V0..V3, I=0x400, FX55 dumps them to memory and advances I by X+1.
    let cpu = run(&[0x6011, 0x6122, 0x6233, 0x6344, 0xA400, 0xF355], 6);
    for (reg, val) in [(0, 0x11), (1, 0x22), (2, 0x33), (3, 0x44)] {
        assert_eq!(cpu.memory[0x400 + reg], val);
    }
    assert_eq!(cpu.i, 0x400 + 4); // I incremented by X+1

    // A fresh CPU loads the same bytes back into V0..V3 via FX65.
    let mut cpu2 = Cpu::new();
    cpu2.memory[0x400..0x404].copy_from_slice(&[0x11, 0x22, 0x33, 0x44]);
    cpu2.load_program(&[0xA400, 0xF365]);
    cpu2.step();
    cpu2.step();
    assert_eq!(&cpu2.v[0..4], &[0x11, 0x22, 0x33, 0x44]);
}

#[test]
fn call_and_return_restore_the_program_counter() {
    // 2NNN calls a subroutine at 0x208 (containing 00EE) then returns.
    // 0x200: CALL 0x208 ; 0x202..: NOPs ; 0x208: RET
    let cpu = run(&[0x2208, 0x0000, 0x0000, 0x0000, 0x00EE], 2);
    // After CALL then RET, the stack is empty and pc is back after the call.
    assert_eq!(cpu.sp, 0);
    assert_eq!(cpu.pc, PROGRAM_START + 2);
}

#[test]
fn draw_sprite_sets_pixels_and_xor_is_self_inverse() {
    // I -> the "0" glyph (0xF0,0x90,0x90,0x90,0xF0) at FONT_START; draw at (0,0).
    let mut cpu = Cpu::new();
    cpu.load_program(&[0xA050, 0x6000, 0x6100, 0xD015]); // I=FONT_START; V0=0; V1=0; draw 5 rows
    for _ in 0..4 {
        cpu.step();
    }
    // Top row 0xF0 = 1111_0000 -> four pixels lit, no collision on a blank screen.
    assert!(cpu.display.get(0, 0));
    assert!(cpu.display.get(3, 0));
    assert!(!cpu.display.get(4, 0));
    assert_eq!(cpu.v[0xF], 0);

    // Drawing the identical sprite again XORs every pixel back off: collision
    // flagged and the screen returns to blank (self-inverse).
    cpu.pc = PROGRAM_START + 6; // rewind to the DXYN instruction
    cpu.step();
    assert_eq!(cpu.v[0xF], 1);
    assert!(!cpu.display.get(0, 0));
    assert!(cpu.display.pixels().iter().all(|&p| !p));
}

#[test]
fn sprite_drawing_wraps_around_the_display_edge() {
    // Draw the 8-wide top row of the "0" glyph starting at x=62; columns spill
    // past width 64 and wrap to x=0,1.
    let mut cpu = Cpu::new();
    cpu.load_program(&[0xA050, 0x603E, 0x6100, 0xD011]); // I=FONT_START; V0=62; V1=0; draw 1 row
    for _ in 0..4 {
        cpu.step();
    }
    assert!(cpu.display.get(62, 0));
    assert!(cpu.display.get(63, 0));
    assert!(cpu.display.get(0, 0)); // wrapped
    assert!(cpu.display.get(1, 0)); // wrapped
}

#[test]
fn random_opcode_masks_the_source_byte() {
    // A deterministic source of 0xFF, ANDed with 0x0F, must yield 0x0F.
    let rng: Box<dyn RandSource> = Box::new(FixedRandSource::new(vec![0xFF]));
    let mut cpu = Cpu::with_rand_source(rng);
    cpu.load_program(&[0xC00F]); // V0 = rand() & 0x0F
    cpu.step();
    assert_eq!(cpu.v[0], 0x0F);
}

#[test]
fn wait_for_key_blocks_until_a_press_arrives() {
    let mut cpu = Cpu::new();
    cpu.load_program(&[0xF00A, 0x6042]); // FX0A wait into V0 ; then V0=0x42
    cpu.step();
    assert_eq!(cpu.waiting_for_key, Some(0));
    let frozen_pc = cpu.pc;
    // While waiting, further steps are no-ops: the trailing 6042 must not run.
    cpu.step();
    assert_eq!(cpu.pc, frozen_pc);
    assert_ne!(cpu.v[0], 0x42);
    // A key press resumes execution and records the key in VX.
    cpu.key_press(0x0A);
    assert_eq!(cpu.waiting_for_key, None);
    assert_eq!(cpu.v[0], 0x0A);
}

#[test]
fn font_address_opcode_points_at_the_glyph() {
    // FX29: I = FONT_START + digit*5. Digit 0xA -> 0x50 + 50.
    let cpu = run(&[0x600A, 0xF029], 2);
    assert_eq!(cpu.i as usize, FONT_START + 0xA * 5);
    // And the byte there is the first row of the 'A' glyph.
    assert_eq!(cpu.memory[cpu.i as usize], FONT_SET[0xA * 5]);
}
