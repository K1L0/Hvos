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

/// Static asymmetric core-partition layout resolved once from the online SVM-capable CPU count.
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
}

impl CorePartition {
    /// Resolve the deterministic static core partition for `online_cpus`.
    pub const fn for_cpus(online_cpus: u32) -> Self {
        let n = if online_cpus == 0 { 1 } else { online_cpus };
        match n {
            1 => Self {
                online_cpus: 1,
                dom0_cpu: 0,
                service_cpu: 0,
                guest_first: 0,
                guest_count: 1,
                asymmetric: false,
            },
            2 => Self {
                online_cpus: 2,
                dom0_cpu: 0,
                service_cpu: 1,
                guest_first: 1,
                guest_count: 1,
                asymmetric: false,
            },
            3 => Self {
                online_cpus: 3,
                dom0_cpu: 0,
                service_cpu: 1,
                guest_first: 2,
                guest_count: 1,
                asymmetric: false,
            },
            _ => Self {
                online_cpus: n,
                dom0_cpu: 0,
                service_cpu: 1,
                guest_first: 2,
                guest_count: n - 2,
                asymmetric: true,
            },
        }
    }

    /// Last physical CPU in the guest pool (inclusive).
    pub const fn guest_last(&self) -> u32 {
        self.guest_first + self.guest_count - 1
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
                    out[0] = self.guest_first + (guest_slot % self.guest_count);
                } else if self.guest_count >= vcpus {
                    // Contiguous non-overlapping monotonic span: cpu(vcpu 0) < cpu(vcpu 1) < ...
                    // Guarantees a strict DAG wait-for order across concurrent multi-vCPU guests.
                    let blocks = self.guest_count / vcpus;
                    let base = self.guest_first + (guest_slot % blocks) * vcpus;
                    for (i, slot) in out.iter_mut().take(count).enumerate() {
                        *slot = base + i as u32;
                    }
                } else {
                    // Fewer guest cores than vCPUs: pin all vCPUs to one guest core so `run_to_end`
                    // uses its single-core round-robin fallback with zero self-wait deadlock.
                    let base = self.guest_first + (guest_slot % self.guest_count);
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
}
