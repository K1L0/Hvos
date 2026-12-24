//! Pure static asymmetric core-pinning policy (card 47.2).
//!
//! Zero `alloc`, `#![no_std]`, host-testable. Computes fixed pCPU assignments per domain role
//! and vCPU count with deterministic fallbacks when fewer than 4 host CPUs are online:
//! - `>= 4` CPUs (`mode=asymmetric`): Core 0 = `dom0`, Core 1 = service (`sys-net`, `sys-firewall`,
//!   `sys-vpn`, `sys-usb`), Cores `2..N` = guest vCPUs.
//! - `< 4` CPUs (`mode=fallback`): deterministic 1-, 2-, and 3-core partitions.
//!
//! Multi-vCPU guests only execute AP vCPUs in parallel when `guest_count >= nr_vcpus`, where they
//! receive strictly monotonic contiguous core spans (`cpu(vcpu 0) < cpu(vcpu 1) < ...`) so the
//! cross-core wait-for graph is a strict DAG (`0 -> i -> j`, making AB-BA deadlocks impossible).

use crate::MAX_VCPUS_PER_DOM;

/// Static scheduling role of a domain (card 47.2).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CoreRole {
    /// Privileged control domain (`dom0`, `id == 1`): compositor, `HidBridge`, top-bar controls.
    Dom0,
    /// Unprivileged service compartments (`sys-net`, `sys-firewall`, `sys-vpn`, `sys-usb`).
    Service,
    /// Regular guest domains (`[1: GUI]`, `[2: WORK]`, `[3: DEBIAN]`, `[DISP*]`, `[VAULT]`, ...).
    Guest,
}

impl CoreRole {
    /// Short lowercase label used in `[smp] pin` boot/domain logs.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dom0 => "dom0",
            Self::Service => "service",
            Self::Guest => "guest",
        }
    }
}

/// Classify a domain's static core-pinning role from its domain ID and name.
pub fn classify_role(dom_id: u32, name: &str) -> CoreRole {
    if dom_id == 1 {
        CoreRole::Dom0
    } else if matches!(name, "sys-net" | "sys-firewall" | "sys-vpn" | "sys-usb") {
        CoreRole::Service
    } else {
        CoreRole::Guest
    }
}

/// Maximum logical CPUs tracked in an SMT-aware guest pool table.
pub const MAX_TOPOLOGY_CPUS: usize = 64;

/// Static asymmetric core-partition layout resolved once from the online SVM-capable CPU count
/// and (when available) physical-core SMT topology (`core_keys`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CorePartition {
    /// Total online SVM-capable CPUs (`>= 1`).
    pub online_cpus: u32,
    /// Physical CPU dedicated to `dom0` (always `0`).
    pub dom0_cpu: u32,
    /// Physical CPU assigned to service domains (`sys-*`).
    pub service_cpu: u32,
    /// First physical CPU in the guest pool (inclusive).
    pub guest_first: u32,
    /// Number of physical CPUs in the guest pool (`>= 1`).
    pub guest_count: u32,
    /// `true` when `online_cpus >= 4` (full 3-tier asymmetric isolation).
    pub asymmetric: bool,
    /// Optional SMT-aware ordered guest CPU list (distinct physical cores not shared with `dom0`
    /// or `service_cpu`, in strictly increasing logical CPU order). When `guest_pool_len == 0`,
    /// guest CPUs are the contiguous range `guest_first..guest_first + guest_count`.
    guest_pool: [u32; MAX_TOPOLOGY_CPUS],
    guest_pool_len: usize,
}

impl CorePartition {
    /// Resolve the deterministic static core partition for `online_cpus`.
    pub const fn for_cpus(online_cpus: u32) -> Self {
        let n = if online_cpus == 0 { 1 } else { online_cpus };
        let empty_pool = [0u32; MAX_TOPOLOGY_CPUS];
        match n {
            1 => Self {
                online_cpus: 1,
                dom0_cpu: 0,
                service_cpu: 0,
                guest_first: 0,
                guest_count: 1,
                asymmetric: false,
                guest_pool: empty_pool,
                guest_pool_len: 0,
            },
            2 => Self {
                online_cpus: 2,
                dom0_cpu: 0,
                service_cpu: 1,
                guest_first: 1,
                guest_count: 1,
                asymmetric: false,
                guest_pool: empty_pool,
                guest_pool_len: 0,
            },
            3 => Self {
                online_cpus: 3,
                dom0_cpu: 0,
                service_cpu: 1,
                guest_first: 2,
                guest_count: 1,
                asymmetric: false,
                guest_pool: empty_pool,
                guest_pool_len: 0,
            },
            _ => Self {
                online_cpus: n,
                dom0_cpu: 0,
                service_cpu: 1,
                guest_first: 2,
                guest_count: n - 2,
                asymmetric: true,
                guest_pool: empty_pool,
                guest_pool_len: 0,
            },
        }
    }

    /// Resolve an SMT-aware static core partition from `online_cpus` and per-CPU physical core
    /// keys (`core_keys[cpu]`).
    ///
    /// - For `online_cpus <= 4` (including QEMU CI `-smp 4`), preserves [`CorePartition::for_cpus`]
    ///   verbatim (`dom0=0`, `svc=1`, `guests=2..=3`).
    /// - For `online_cpus > 4` (e.g. Ryzen 9 7900X 12C/24T), places `service_cpu` on a physical
    ///   core distinct from `dom0` (Core 0), and populates the guest pool with one primary thread
    ///   per distinct remaining physical core in strictly increasing logical CPU order so multi-
    ///   vCPU guests (`[1: GUI]` 4 vCPUs) never share physical cores with `dom0`, `sys-net`, or
    ///   their own sibling vCPUs.
    pub fn for_topology(online_cpus: u32, core_keys: &[u32]) -> Self {
        let mut p = Self::for_cpus(online_cpus);
        let n = (online_cpus as usize).min(MAX_TOPOLOGY_CPUS);
        if online_cpus <= 4 || core_keys.len() < n {
            return p;
        }
        let k_dom0 = core_keys[0];
        let mut svc_cpu = 1u32;
        for (c, &k) in core_keys[..n].iter().enumerate().skip(1) {
            if k != k_dom0 {
                svc_cpu = c as u32;
                break;
            }
        }
        let k_svc = core_keys[svc_cpu as usize];
        let mut pool = [0u32; MAX_TOPOLOGY_CPUS];
        let mut seen_keys = [0u32; MAX_TOPOLOGY_CPUS];
        let mut len = 0usize;

        // Pass 1: one logical thread per distinct physical core not used by `dom0` or `service`.
        for (c, &k) in core_keys[..n].iter().enumerate().skip(1) {
            if c as u32 == svc_cpu || k == k_dom0 || k == k_svc {
                continue;
            }
            if seen_keys[..len].contains(&k) {
                continue;
            }
            pool[len] = c as u32;
            seen_keys[len] = k;
            len += 1;
        }
        if len >= 2 {
            p.service_cpu = svc_cpu;
            p.guest_first = pool[0];
            p.guest_count = len as u32;
            p.guest_pool = pool;
            p.guest_pool_len = len;
        }
        p
    }

    /// Last physical CPU in the guest pool (inclusive).
    pub const fn guest_last(&self) -> u32 {
        if self.guest_pool_len > 0 {
            self.guest_pool[self.guest_pool_len - 1]
        } else {
            self.guest_first + self.guest_count - 1
        }
    }

    /// Logical CPU ID at position `idx` inside the guest pool.
    #[inline]
    pub const fn guest_cpu_at(&self, idx: u32) -> u32 {
        if self.guest_pool_len > 0 {
            self.guest_pool[(idx as usize) % self.guest_pool_len]
        } else {
            self.guest_first + (idx % self.guest_count)
        }
    }

    /// Mode label for `[smp] pin layout:` serial logs.
    pub const fn mode_str(&self) -> &'static str {
        if self.asymmetric {
            "asymmetric"
        } else {
            "fallback"
        }
    }

    /// Compute static pCPU assignments for a domain with `role`, `nr_vcpus` (`1..=MAX_VCPUS_PER_DOM`),
    /// and monotonic `guest_slot` (only used when `role == CoreRole::Guest`).
    ///
    /// Writes `count` core IDs into `out[0..count]` and returns `count`.
    pub fn assign_vcpus(
        &self,
        role: CoreRole,
        nr_vcpus: u32,
        guest_slot: u32,
        out: &mut [u32; MAX_VCPUS_PER_DOM as usize],
    ) -> usize {
        let count = nr_vcpus.clamp(1, MAX_VCPUS_PER_DOM) as usize;
        match role {
            CoreRole::Dom0 => {
                for slot in out.iter_mut().take(count) {
                    *slot = self.dom0_cpu;
                }
            }
            CoreRole::Service => {
                for slot in out.iter_mut().take(count) {
                    *slot = self.service_cpu;
                }
            }
            CoreRole::Guest => {
                let vcpus = count as u32;
                if vcpus == 1 {
                    out[0] = self.guest_cpu_at(guest_slot);
                } else if self.guest_count >= vcpus {
                    // Contiguous non-overlapping monotonic span in the guest pool:
                    // `cpu(vcpu 0) < cpu(vcpu 1) < ...` guarantees a strict DAG wait-for order.
                    let blocks = self.guest_count / vcpus;
                    let base = (guest_slot % blocks) * vcpus;
                    for (i, slot) in out.iter_mut().take(count).enumerate() {
                        *slot = self.guest_cpu_at(base + i as u32);
                    }
                } else {
                    // Fewer guest cores than vCPUs: pin all vCPUs to one guest core so `run_to_end`
                    // uses its single-core round-robin fallback with zero self-wait deadlock.
                    let base = self.guest_cpu_at(guest_slot);
                    for slot in out.iter_mut().take(count) {
                        *slot = base;
                    }
                }
            }
        }
        count
    }

    /// True iff `ap_cpus` is non-empty, every AP core is strictly greater than `bsp_cpu`,
    /// all AP cores are pairwise distinct, and every core is `< self.online_cpus`.
    pub fn can_run_ap_parallel(&self, bsp_cpu: u32, ap_cpus: &[u32]) -> bool {
        if ap_cpus.is_empty() || bsp_cpu >= self.online_cpus {
            return false;
        }
        for (i, &cpu) in ap_cpus.iter().enumerate() {
            if cpu <= bsp_cpu || cpu >= self.online_cpus {
                return false;
            }
            for &prev in &ap_cpus[..i] {
                if prev == cpu {
                    return false;
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_roles_separates_dom0_services_and_guests() {
        assert_eq!(classify_role(1, "dom0"), CoreRole::Dom0);
        assert_eq!(classify_role(1, "dom0-test"), CoreRole::Dom0);
        for svc in ["sys-net", "sys-firewall", "sys-vpn", "sys-usb"] {
            assert_eq!(classify_role(2, svc), CoreRole::Service);
        }
        for guest in ["gui", "work", "debian-13", "vault", "disp1", "sys-other"] {
            assert_eq!(classify_role(3, guest), CoreRole::Guest);
        }
    }

    #[test]
    fn four_core_asymmetric_layout_and_guest_assignment() {
        let p = CorePartition::for_cpus(4);
        assert!(p.asymmetric);
        assert_eq!(p.mode_str(), "asymmetric");
        assert_eq!(p.dom0_cpu, 0);
        assert_eq!(p.service_cpu, 1);
        assert_eq!((p.guest_first, p.guest_last(), p.guest_count), (2, 3, 2));

        let mut out = [0u32; MAX_VCPUS_PER_DOM as usize];
        assert_eq!(p.assign_vcpus(CoreRole::Dom0, 1, 0, &mut out), 1);
        assert_eq!(out[0], 0);

        assert_eq!(p.assign_vcpus(CoreRole::Service, 1, 99, &mut out), 1);
        assert_eq!(out[0], 1);

        // Two 1-vCPU guests (`vm-smp-test` / `[WORK]` + `[DEBIAN]`) land on distinct cores 2 & 3.
        assert_eq!(p.assign_vcpus(CoreRole::Guest, 1, 0, &mut out), 1);
        assert_eq!(out[0], 2);
        assert_eq!(p.assign_vcpus(CoreRole::Guest, 1, 1, &mut out), 1);
        assert_eq!(out[0], 3);
        assert_eq!(p.assign_vcpus(CoreRole::Guest, 1, 2, &mut out), 1);
        assert_eq!(out[0], 2);

        // 2-vCPU guest (`[1: GUI]` XFCE / `fbDOOM`) always spans strictly monotonic [2, 3].
        assert_eq!(p.assign_vcpus(CoreRole::Guest, 2, 0, &mut out), 2);
        assert_eq!(&out[..2], &[2, 3]);
        assert!(p.can_run_ap_parallel(out[0], &out[1..2]));
        assert_eq!(p.assign_vcpus(CoreRole::Guest, 2, 1, &mut out), 2);
        assert_eq!(&out[..2], &[2, 3]);
        assert!(p.can_run_ap_parallel(out[0], &out[1..2]));

        // 4-vCPU guest on 4-core host (guest_count=2 < 4) falls back to one guest core (no deadlock).
        assert_eq!(p.assign_vcpus(CoreRole::Guest, 4, 1, &mut out), 4);
        assert_eq!(&out[..4], &[3, 3, 3, 3]);
        assert!(!p.can_run_ap_parallel(out[0], &out[1..4]));
    }

    #[test]
    fn six_and_eight_core_layouts_use_non_overlapping_monotonic_spans() {
        let p6 = CorePartition::for_cpus(6);
        assert!(p6.asymmetric);
        assert_eq!((p6.guest_first, p6.guest_last(), p6.guest_count), (2, 5, 4));
        let mut out = [0u32; MAX_VCPUS_PER_DOM as usize];
        assert_eq!(p6.assign_vcpus(CoreRole::Guest, 2, 0, &mut out), 2);
        assert_eq!(&out[..2], &[2, 3]);
        assert!(p6.can_run_ap_parallel(out[0], &out[1..2]));
        assert_eq!(p6.assign_vcpus(CoreRole::Guest, 2, 1, &mut out), 2);
        assert_eq!(&out[..2], &[4, 5]);
        assert!(p6.can_run_ap_parallel(out[0], &out[1..2]));

        let p8 = CorePartition::for_cpus(8);
        assert_eq!((p8.guest_first, p8.guest_last(), p8.guest_count), (2, 7, 6));
        assert_eq!(p8.assign_vcpus(CoreRole::Guest, 4, 0, &mut out), 4);
        assert_eq!(&out[..4], &[2, 3, 4, 5]);
        assert!(p8.can_run_ap_parallel(out[0], &out[1..4]));
    }

    #[test]
    fn fallback_layouts_for_one_two_and_three_cpus() {
        let mut out = [0u32; MAX_VCPUS_PER_DOM as usize];

        let p1 = CorePartition::for_cpus(1);
        assert!(!p1.asymmetric);
        assert_eq!(p1.mode_str(), "fallback");
        assert_eq!(
            (p1.dom0_cpu, p1.service_cpu, p1.guest_first, p1.guest_last()),
            (0, 0, 0, 0)
        );
        assert_eq!(p1.assign_vcpus(CoreRole::Guest, 2, 0, &mut out), 2);
        assert_eq!(&out[..2], &[0, 0]);
        assert!(!p1.can_run_ap_parallel(out[0], &out[1..2]));

        let p2 = CorePartition::for_cpus(2);
        assert!(!p2.asymmetric);
        assert_eq!(
            (p2.dom0_cpu, p2.service_cpu, p2.guest_first, p2.guest_last()),
            (0, 1, 1, 1)
        );
        assert_eq!(p2.assign_vcpus(CoreRole::Service, 1, 0, &mut out), 1);
        assert_eq!(out[0], 1);
        assert_eq!(p2.assign_vcpus(CoreRole::Guest, 2, 0, &mut out), 2);
        assert_eq!(&out[..2], &[1, 1]);
        assert!(!p2.can_run_ap_parallel(out[0], &out[1..2]));

        let p3 = CorePartition::for_cpus(3);
        assert!(!p3.asymmetric);
        assert_eq!(
            (p3.dom0_cpu, p3.service_cpu, p3.guest_first, p3.guest_last()),
            (0, 1, 2, 2)
        );
        assert_eq!(p3.assign_vcpus(CoreRole::Service, 1, 0, &mut out), 1);
        assert_eq!(out[0], 1);
        assert_eq!(p3.assign_vcpus(CoreRole::Guest, 2, 0, &mut out), 2);
        assert_eq!(&out[..2], &[2, 2]);
        assert!(!p3.can_run_ap_parallel(out[0], &out[1..2]));
    }

    #[test]
    fn smt_topology_spreads_gui_vcpus_across_distinct_physical_cores() {
        let mut out = [0u32; MAX_VCPUS_PER_DOM as usize];

        // Case 1: Interleaved 12C/24T Ryzen 9 7900X MADT: [0,0, 1,1, 2,2, ..., 11,11].
        let mut interleaved = [0u32; 24];
        for i in 0..24 {
            interleaved[i] = (i / 2) as u32;
        }
        let p_int = CorePartition::for_topology(24, &interleaved);
        assert_eq!(p_int.dom0_cpu, 0); // core 0
        assert_eq!(p_int.service_cpu, 2); // core 1 (never shares core 0 with dom0)
        assert_eq!(p_int.guest_count, 10); // cores 2..11 (10 distinct physical cores)
        assert_eq!(p_int.assign_vcpus(CoreRole::Guest, 4, 0, &mut out), 4);
        assert_eq!(&out[..4], &[4, 6, 8, 10]); // 4 distinct physical cores, strictly monotonic
        assert!(p_int.can_run_ap_parallel(out[0], &out[1..4]));
        // Zero physical-core overlap with dom0 (core 0) or service (core 1).
        for &c in &out[..4] {
            assert_ne!(
                interleaved[c as usize],
                interleaved[p_int.dom0_cpu as usize]
            );
            assert_ne!(
                interleaved[c as usize],
                interleaved[p_int.service_cpu as usize]
            );
        }

        // Case 2: Split 12C/24T MADT: [0..11, 0..11].
        let mut split = [0u32; 24];
        for i in 0..24 {
            split[i] = (i % 12) as u32;
        }
        let p_spl = CorePartition::for_topology(24, &split);
        assert_eq!(p_spl.dom0_cpu, 0);
        assert_eq!(p_spl.service_cpu, 1);
        assert_eq!(p_spl.guest_count, 10);
        assert_eq!(p_spl.assign_vcpus(CoreRole::Guest, 4, 0, &mut out), 4);
        assert_eq!(&out[..4], &[2, 3, 4, 5]);
        assert!(p_spl.can_run_ap_parallel(out[0], &out[1..4]));

        // Case 3: QEMU CI -smp 4 remains 100% unchanged regardless of core_keys.
        let q4 = CorePartition::for_topology(4, &[0, 0, 1, 1]);
        assert_eq!(q4, CorePartition::for_cpus(4));
        assert_eq!(q4.assign_vcpus(CoreRole::Guest, 2, 0, &mut out), 2);
        assert_eq!(&out[..2], &[2, 3]);
    }
}
