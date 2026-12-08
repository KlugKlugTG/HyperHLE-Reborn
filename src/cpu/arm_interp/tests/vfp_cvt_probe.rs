use touchHLE_arm_interp::{Context, Interp};

fn run(word: u32, mut ctx: Context) -> Context {
    let mut mem = vec![0u8; 0x10000];
    mem[0x1000..0x1004].copy_from_slice(&word.to_le_bytes());
    mem[0x1004..0x1008].copy_from_slice(&0xeafffffEu32.to_le_bytes());
    let mut interp = unsafe { Interp::new(mem.as_mut_ptr(), mem.len() as u64, 1) };
    interp.swap_context(&mut ctx);
    let mut ticks = 10;
    interp.run_or_step(Some(&mut ticks));
    interp.swap_context(&mut ctx);
    ctx
}

#[test]
fn vcvt_s32_f32() {
    let mut ctx = Context::new();
    ctx.cpsr = 0x10;
    ctx.regs[15] = 0x1000;
    ctx.extregs[16] = 512.0f32.to_bits();
    let out = run(0xeebd8ac8, ctx);
    println!("s16 = {:#x} ({})", out.extregs[16], out.extregs[16]);
    assert_eq!(out.extregs[16], 512);
}

#[test]
fn vcvt_s32_f64() {
    // vcvt.s32.f64 s14, d7
    let mut ctx = Context::new();
    ctx.cpsr = 0x10;
    ctx.regs[15] = 0x1000;
    let bits = (512.0f64).to_bits();
    ctx.extregs[14] = bits as u32;
    ctx.extregs[15] = (bits >> 32) as u32;
    let out = run(0xeebd7bc7, ctx);
    println!("s14 = {:#x} ({})", out.extregs[14], out.extregs[14]);
    assert_eq!(out.extregs[14], 512);
}

#[test]
fn vcvt_u32_f32() {
    // vcvt.u32.f32 s14, s14
    let mut ctx = Context::new();
    ctx.cpsr = 0x10;
    ctx.regs[15] = 0x1000;
    ctx.extregs[14] = 300.0f32.to_bits();
    let out = run(0xeebc7ac7, ctx);
    println!("s14 = {:#x} ({})", out.extregs[14], out.extregs[14]);
    assert_eq!(out.extregs[14], 300);
}
