use core::mem::{offset_of, size_of};
use hv_abi::*;

#[test]
fn hypercall_numbers() {
    let table = [
        (0u64, Hc::Version),
        (1, Hc::ConsoleWrite),
        (2, Hc::ConsoleRead),
        (3, Hc::SchedYield),
        (4, Hc::SysInfo),
        (16, Hc::DomCreate),
        (17, Hc::DomBuild),
        (18, Hc::DomUnpause),
        (19, Hc::DomPause),
        (20, Hc::DomDestroy),
        (21, Hc::DomList),
        (31, Hc::Shutdown),
    ];
    for (n, h) in table {
        assert_eq!(Hc::from_u64(n), Some(h));
        assert_eq!(h as u64, n);
    }
    for n in [5u64, 6, 15, 26, 30, 32, 100, u64::MAX] {
        assert_eq!(Hc::from_u64(n), None);
    }
}

#[test]
fn errno_values() {
    assert_eq!(Errno::Perm as i64, -1);
    assert_eq!(Errno::NoEnt as i64, -2);
    assert_eq!(Errno::NoMem as i64, -12);
    assert_eq!(Errno::Fault as i64, -14);
    assert_eq!(Errno::Busy as i64, -16);
    assert_eq!(Errno::Exist as i64, -17);
    assert_eq!(Errno::Inval as i64, -22);
    assert_eq!(Errno::NoSys as i64, -38);
    assert_eq!(Errno::from_i64(-22), Some(Errno::Inval));
    assert_eq!(Errno::from_i64(-38), Some(Errno::NoSys));
    assert_eq!(Errno::from_i64(-3), None);
    assert_eq!(Errno::from_i64(0), None);
    assert_eq!(Errno::from_i64(5), None);
}

#[test]
fn encode_and_decode() {
    assert_eq!(encode(Ok(0)), 0);
    assert_eq!(encode(Ok(42)), 42);
    assert_eq!(encode(Err(Errno::NoSys)), -38);
    assert_eq!(decode(7), Ok(7));
    assert_eq!(decode(0), Ok(0));
    assert_eq!(decode(-14), Err(Errno::Fault));
    assert_eq!(decode(-9999), Err(Errno::Inval));
}

#[test]
fn versions() {
    assert_eq!(ABI_VERSION, 1);
    assert_eq!(HV_VERSION, 1);
    assert_eq!(version_word(1, 1), 0x0001_0001);
    assert_eq!(version_word(2, 0x1234), 0x0002_1234);
    assert_eq!(split_version(0x0002_1234), (2, 0x1234));
}

#[test]
fn enums() {
    assert_eq!(ImageKind::Elf64 as u32, 0);
    assert_eq!(ImageKind::Flat as u32, 1);
    assert_eq!(DomState::Created as u32, 0);
    assert_eq!(DomState::Running as u32, 1);
    assert_eq!(DomState::Paused as u32, 2);
    assert_eq!(DomState::Dying as u32, 3);
    assert_eq!(DomState::from_u32(2), Some(DomState::Paused));
    assert_eq!(DomState::from_u32(4), None);
}

#[test]
fn struct_layouts() {
    assert_eq!(size_of::<SysInfo>(), 104);
    assert_eq!(offset_of!(SysInfo, abi), 0);
    assert_eq!(offset_of!(SysInfo, hv_version), 4);
    assert_eq!(offset_of!(SysInfo, nr_cpus), 8);
    assert_eq!(offset_of!(SysInfo, nr_domains), 12);
    assert_eq!(offset_of!(SysInfo, total_pages), 16);
    assert_eq!(offset_of!(SysInfo, pool_free_pages), 24);
    assert_eq!(offset_of!(SysInfo, tsc_khz), 32);
    assert_eq!(offset_of!(SysInfo, vendor), 40);
    assert_eq!(offset_of!(SysInfo, brand), 56);

    assert_eq!(size_of::<DomInfo>(), 48);
    assert_eq!(offset_of!(DomInfo, id), 0);
    assert_eq!(offset_of!(DomInfo, state), 4);
    assert_eq!(offset_of!(DomInfo, flags), 8);
    assert_eq!(offset_of!(DomInfo, nr_vcpus), 12);
    assert_eq!(offset_of!(DomInfo, mem_pages), 16);
    assert_eq!(offset_of!(DomInfo, cpu_time_ns), 24);
    assert_eq!(offset_of!(DomInfo, name), 32);

    assert_eq!(size_of::<DomCreate>(), 40);
    assert_eq!(offset_of!(DomCreate, abi), 0);
    assert_eq!(offset_of!(DomCreate, flags), 4);
    assert_eq!(offset_of!(DomCreate, mem_pages), 8);
    assert_eq!(offset_of!(DomCreate, nr_vcpus), 16);
    assert_eq!(offset_of!(DomCreate, name), 24);

    assert_eq!(size_of::<DomBuild>(), 32);
    assert_eq!(offset_of!(DomBuild, domid), 0);
    assert_eq!(offset_of!(DomBuild, kind), 4);
    assert_eq!(offset_of!(DomBuild, src_gpa), 8);
    assert_eq!(offset_of!(DomBuild, src_len), 16);
    assert_eq!(offset_of!(DomBuild, load_gpa), 24);
}
