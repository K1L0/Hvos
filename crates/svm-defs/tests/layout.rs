use svm_defs::*;

fn page() -> Vec<u8> {
    vec![0u8; 4096]
}

#[test]
fn control_area_offsets() {
    assert_eq!(OFF_INTERCEPT_CR, 0x000);
    assert_eq!(OFF_INTERCEPT_DR, 0x004);
    assert_eq!(OFF_INTERCEPT_EXC, 0x008);
    assert_eq!(OFF_INTERCEPT_W3, 0x00C);
    assert_eq!(OFF_INTERCEPT_W4, 0x010);
    assert_eq!(OFF_IOPM_BASE, 0x040);
    assert_eq!(OFF_MSRPM_BASE, 0x048);
    assert_eq!(OFF_TSC_OFFSET, 0x050);
    assert_eq!(OFF_ASID, 0x058);
    assert_eq!(OFF_TLB_CTL, 0x05C);
    assert_eq!(OFF_INT_CTL, 0x060);
    assert_eq!(OFF_INT_VECTOR, 0x064);
    assert_eq!(OFF_INT_STATE, 0x068);
    assert_eq!(OFF_EXIT_CODE, 0x070);
    assert_eq!(OFF_EXIT_INFO1, 0x078);
    assert_eq!(OFF_EXIT_INFO2, 0x080);
    assert_eq!(OFF_EXIT_INT_INFO, 0x088);
    assert_eq!(OFF_NESTED_CTL, 0x090);
    assert_eq!(OFF_EVENT_INJ, 0x0A8);
    assert_eq!(OFF_NESTED_CR3, 0x0B0);
    assert_eq!(OFF_CLEAN, 0x0C0);
    assert_eq!(OFF_NEXT_RIP, 0x0C8);
    assert_eq!(OFF_INSN_LEN, 0x0D0);
    assert_eq!(OFF_INSN_BYTES, 0x0D1);
    assert_eq!(INT_CTL_V_INTR_MASKING, 1u32 << 24);
    assert_eq!(NESTED_CTL_NP_ENABLE, 1u64);
}

#[test]
fn save_area_offsets() {
    assert_eq!(OFF_ES, 0x400);
    assert_eq!(OFF_CS, 0x410);
    assert_eq!(OFF_SS, 0x420);
    assert_eq!(OFF_DS, 0x430);
    assert_eq!(OFF_FS, 0x440);
    assert_eq!(OFF_GS, 0x450);
    assert_eq!(OFF_GDTR, 0x460);
    assert_eq!(OFF_LDTR, 0x470);
    assert_eq!(OFF_IDTR, 0x480);
    assert_eq!(OFF_TR, 0x490);
    assert_eq!(OFF_CPL, 0x4CB);
    assert_eq!(OFF_EFER, 0x4D0);
    assert_eq!(OFF_CR4, 0x548);
    assert_eq!(OFF_CR3, 0x550);
    assert_eq!(OFF_CR0, 0x558);
    assert_eq!(OFF_DR7, 0x560);
    assert_eq!(OFF_DR6, 0x568);
    assert_eq!(OFF_RFLAGS, 0x570);
    assert_eq!(OFF_RIP, 0x578);
    assert_eq!(OFF_RSP, 0x5D8);
    assert_eq!(OFF_RAX, 0x5F8);
    assert_eq!(OFF_STAR, 0x600);
    assert_eq!(OFF_LSTAR, 0x608);
    assert_eq!(OFF_CSTAR, 0x610);
    assert_eq!(OFF_SFMASK, 0x618);
    assert_eq!(OFF_KERNEL_GS_BASE, 0x620);
    assert_eq!(OFF_SYSENTER_CS, 0x628);
    assert_eq!(OFF_SYSENTER_ESP, 0x630);
    assert_eq!(OFF_SYSENTER_EIP, 0x638);
    assert_eq!(OFF_CR2, 0x640);
    assert_eq!(OFF_G_PAT, 0x668);
    assert_eq!(OFF_DBGCTL, 0x670);
}

#[test]
fn view_roundtrip_and_endianness() {
    let mut p = page();
    {
        let mut v = VmcbView::new(&mut p);
        v.set_u16(0x10, 0xBEEF);
        v.set_u32(0x20, 0x1122_3344);
        v.set_u64(0x30, 0x0102_0304_0506_0708);
        assert_eq!(v.u16_at(0x10), 0xBEEF);
        assert_eq!(v.u32_at(0x20), 0x1122_3344);
        assert_eq!(v.u64_at(0x30), 0x0102_0304_0506_0708);
    }
    assert_eq!(&p[0x10..0x12], &[0xEF, 0xBE]);
    assert_eq!(&p[0x20..0x24], &[0x44, 0x33, 0x22, 0x11]);
    assert_eq!(&p[0x30..0x38], &[8, 7, 6, 5, 4, 3, 2, 1]);
}

#[test]
fn view_last_bytes_ok() {
    let mut p = page();
    let mut v = VmcbView::new(&mut p);
    v.set_u64(4088, 0xAABB_CCDD_EEFF_0011);
    assert_eq!(v.u64_at(4088), 0xAABB_CCDD_EEFF_0011);
}

#[test]
#[should_panic]
fn view_out_of_range_panics() {
    let mut p = page();
    let v = VmcbView::new(&mut p);
    let _ = v.u64_at(4090);
}

#[test]
#[should_panic]
fn view_wrong_size_panics() {
    let mut p = vec![0u8; 100];
    let _ = VmcbView::new(&mut p);
}

#[test]
fn segment_record_layout() {
    let mut p = page();
    {
        let mut v = VmcbView::new(&mut p);
        v.set_seg(
            OFF_CS,
            0x08,
            ATTR_CODE64,
            0xFFFF_FFFF,
            0x1234_5678_9ABC_DEF0,
        );
        assert_eq!(
            v.seg(OFF_CS),
            (0x08, ATTR_CODE64, 0xFFFF_FFFF, 0x1234_5678_9ABC_DEF0)
        );
    }
    assert_eq!(&p[0x410..0x412], &[0x08, 0x00]);
    assert_eq!(&p[0x412..0x414], &[0x9B, 0x02]);
    assert_eq!(&p[0x414..0x418], &[0xFF, 0xFF, 0xFF, 0xFF]);
    assert_eq!(
        &p[0x418..0x420],
        &[0xF0, 0xDE, 0xBC, 0x9A, 0x78, 0x56, 0x34, 0x12]
    );
}

#[test]
fn segment_attribs() {
    assert_eq!(ATTR_CODE64, 0x29B);
    assert_eq!(ATTR_DATA, 0x093);
    assert_eq!(ATTR_TSS_BUSY, 0x08B);
    assert_eq!(ATTR_LDTR, 0x082);
}

#[test]
fn intercept_bits() {
    assert_eq!(W3_INTR, 1 << 0);
    assert_eq!(W3_NMI, 1 << 1);
    assert_eq!(W3_CPUID, 1 << 18);
    assert_eq!(W3_HLT, 1 << 24);
    assert_eq!(W3_IOIO, 1 << 27);
    assert_eq!(W3_MSR, 1 << 28);
    assert_eq!(W3_SHUTDOWN, 1 << 31);
    assert_eq!(W4_VMRUN, 1 << 0);
    assert_eq!(W4_VMMCALL, 1 << 1);
    assert_eq!(W4_VMLOAD, 1 << 2);
    assert_eq!(W4_VMSAVE, 1 << 3);
    assert_eq!(W4_STGI, 1 << 4);
    assert_eq!(W4_CLGI, 1 << 5);
    assert_eq!(W4_SKINIT, 1 << 6);
    assert_eq!(W4_XSETBV, 1 << 13);
}

#[test]
fn exit_codes_and_names() {
    assert_eq!(EXIT_EXCP_BASE, 0x40);
    assert_eq!(EXIT_INTR, 0x60);
    assert_eq!(EXIT_NMI, 0x61);
    assert_eq!(EXIT_CPUID, 0x72);
    assert_eq!(EXIT_HLT, 0x78);
    assert_eq!(EXIT_IOIO, 0x7B);
    assert_eq!(EXIT_MSR, 0x7C);
    assert_eq!(EXIT_SHUTDOWN, 0x7F);
    assert_eq!(EXIT_VMRUN, 0x80);
    assert_eq!(EXIT_VMMCALL, 0x81);
    assert_eq!(EXIT_NPF, 0x400);
    assert_eq!(EXIT_INVALID, u64::MAX);
    assert_eq!(exit_name(0x72), "CPUID");
    assert_eq!(exit_name(0x78), "HLT");
    assert_eq!(exit_name(0x7B), "IOIO");
    assert_eq!(exit_name(0x7C), "MSR");
    assert_eq!(exit_name(0x7F), "SHUTDOWN");
    assert_eq!(exit_name(0x80), "VMRUN");
    assert_eq!(exit_name(0x81), "VMMCALL");
    assert_eq!(exit_name(0x400), "NPF");
    assert_eq!(exit_name(u64::MAX), "INVALID");
    assert_eq!(exit_name(0x46), "EXCEPTION");
    assert_eq!(exit_name(0x60), "INTR");
    assert_eq!(exit_name(0x61), "NMI");
    assert_eq!(exit_name(0x9999), "UNKNOWN");
}

#[test]
fn exception_vector_decode() {
    assert_eq!(exception_vector(0x40), Some(0));
    assert_eq!(exception_vector(0x46), Some(6));
    assert_eq!(exception_vector(0x4E), Some(14));
    assert_eq!(exception_vector(0x5F), Some(31));
    assert_eq!(exception_vector(0x3F), None);
    assert_eq!(exception_vector(0x60), None);
}

#[test]
fn ioio_decode() {
    let w = IoioInfo::decode((0x3F8u64 << 16) | (1 << 4), 0xFFFF_8000_0000_1234);
    assert_eq!(w.port, 0x3F8);
    assert!(!w.is_in);
    assert_eq!(w.size, 1);
    assert!(!w.string && !w.rep);
    assert_eq!(w.next_rip, 0xFFFF_8000_0000_1234);

    let r = IoioInfo::decode((0xCFCu64 << 16) | 1 | (1 << 6), 0);
    assert_eq!(r.port, 0xCFC);
    assert!(r.is_in);
    assert_eq!(r.size, 4);

    let s = IoioInfo::decode((0x60u64 << 16) | 1 | (1 << 5) | (1 << 2) | (1 << 3), 0);
    assert_eq!(s.size, 2);
    assert!(s.string && s.rep);
}

#[test]
fn npf_decode() {
    let n = NpfInfo::decode(0b1_0011, 0x1234_5000);
    assert!(n.present);
    assert!(n.write);
    assert!(!n.user);
    assert!(!n.reserved);
    assert!(n.fetch);
    assert_eq!(n.gpa, 0x1234_5000);
    let m = NpfInfo::decode(0b0_1100, 0);
    assert!(!m.present && !m.write);
    assert!(m.user && m.reserved && !m.fetch);
}

#[test]
fn event_injection() {
    assert_eq!(EVT_EXT_INTR, 0);
    assert_eq!(EVT_NMI, 2);
    assert_eq!(EVT_EXCEPTION, 3);
    assert_eq!(EVT_SOFT, 4);
    assert_eq!(event_inj(13, EVT_EXCEPTION, Some(0)), 0x0000_0000_8000_0B0D);
    assert_eq!(event_inj(13, EVT_EXCEPTION, Some(5)), 0x0000_0005_8000_0B0D);
    assert_eq!(event_inj(6, EVT_EXCEPTION, None), 0x0000_0000_8000_0306);
    assert_eq!(event_inj(2, EVT_NMI, None), 0x0000_0000_8000_0202);
}

#[test]
fn msrpm_bit_positions() {
    assert_eq!(MSRPM_SIZE, 8192);
    assert_eq!(IOPM_SIZE, 12288);
    assert_eq!(msrpm_bit(0, false), Some((0, 0)));
    assert_eq!(msrpm_bit(0, true), Some((0, 1)));
    assert_eq!(msrpm_bit(4, false), Some((1, 0)));
    assert_eq!(msrpm_bit(0xC000_0080, false), Some((0x820, 0)));
    assert_eq!(msrpm_bit(0xC000_0080, true), Some((0x820, 1)));
    assert_eq!(msrpm_bit(0xC001_0114, false), Some((0x1045, 0)));
    assert_eq!(msrpm_bit(0x1234_5678, false), None);
    assert_eq!(msrpm_bit(0x2000, false), None);
}

#[test]
fn iopm_bit_positions() {
    assert_eq!(iopm_bit(0), (0, 0));
    assert_eq!(iopm_bit(0x3F8), (0x7F, 0));
    assert_eq!(iopm_bit(0xCFD), (0x19F, 5));
}

const EFER_OK: u64 = (1 << 8) | (1 << 10) | (1 << 11) | (1 << 12);
const CR0_OK: u64 = 0x8005_0033;
const CR4_OK: u64 = 1 << 5;

#[test]
fn precheck_ok() {
    assert_eq!(
        vmrun_precheck(EFER_OK, CR0_OK, CR4_OK, ATTR_CODE64, W4_VMRUN, 1),
        Ok(())
    );
    // CD=1 NW=1 is legal
    let cr0 = CR0_OK | (1 << 30) | (1 << 29);
    assert_eq!(
        vmrun_precheck(EFER_OK, cr0, CR4_OK, ATTR_CODE64, W4_VMRUN | W4_VMMCALL, 7),
        Ok(())
    );
}

#[test]
fn precheck_errors() {
    assert_eq!(
        vmrun_precheck(
            EFER_OK & !(1 << 12),
            CR0_OK,
            CR4_OK,
            ATTR_CODE64,
            W4_VMRUN,
            1
        ),
        Err("efer.svme clear")
    );
    assert_eq!(
        vmrun_precheck(EFER_OK, CR0_OK, CR4_OK, ATTR_CODE64, 0, 1),
        Err("vmrun not intercepted")
    );
    assert_eq!(
        vmrun_precheck(EFER_OK, CR0_OK, CR4_OK, ATTR_CODE64, W4_VMRUN, 0),
        Err("asid zero")
    );
    assert_eq!(
        vmrun_precheck(
            EFER_OK,
            CR0_OK | (1 << 29),
            CR4_OK,
            ATTR_CODE64,
            W4_VMRUN,
            1
        ),
        Err("cr0 cd=0 nw=1")
    );
    assert_eq!(
        vmrun_precheck(
            EFER_OK,
            CR0_OK | (1 << 32),
            CR4_OK,
            ATTR_CODE64,
            W4_VMRUN,
            1
        ),
        Err("cr0 high bits")
    );
    assert_eq!(
        vmrun_precheck(EFER_OK, CR0_OK, 0, ATTR_CODE64, W4_VMRUN, 1),
        Err("lme+pg without pae")
    );
    assert_eq!(
        vmrun_precheck(EFER_OK, CR0_OK & !1, CR4_OK, ATTR_CODE64, W4_VMRUN, 1),
        Err("lme+pg+pae without pe")
    );
    assert_eq!(
        vmrun_precheck(EFER_OK, CR0_OK, CR4_OK, ATTR_CODE64 | 0x400, W4_VMRUN, 1),
        Err("cs.l and cs.d")
    );
}

#[test]
fn insn_len_fallback_decoder() {
    assert_eq!(insn_len_fallback(&[0x0F, 0xA2, 0x90]), Some(2));
    assert_eq!(insn_len_fallback(&[0x0F, 0x01, 0xD9, 0x90]), Some(3));
    assert_eq!(insn_len_fallback(&[0xF4, 0x90, 0x90]), Some(1));
    assert_eq!(insn_len_fallback(&[0x90, 0x90, 0x90]), None);
    assert_eq!(insn_len_fallback(&[0x0F]), None);
    assert_eq!(insn_len_fallback(&[]), None);
}
