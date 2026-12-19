// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

//! Remote Linux host environment detection and hardware performance monitoring
//! (total CPU, peak single-core CPU, RAM/Swap, disk space + low-space warning,
//! and network RX/TX throughput).

use std::collections::HashMap;
use std::time::Duration;

use chrono::Utc;

use crate::api::vps::ssh::VpsSession;
use crate::api::vps::types::{
    VpsHostProbeInfo, VpsKeepaliveBackend, VpsNodeMetrics,
};
use crate::{ErrorKind, Result};

const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const METRICS_TIMEOUT: Duration = Duration::from_secs(10);
/// Disk low-space redline: < 2 GiB free OR < 10% free.
const DISK_LOW_BYTES_THRESHOLD: u64 = 2 * 1024 * 1024 * 1024;
const DISK_LOW_RATIO_THRESHOLD: f64 = 0.10;

const HOST_PROBE_SCRIPT: &str = r#"
arch=$(uname -m 2>/dev/null || echo unknown)
if ldd --version 2>&1 | grep -qi musl; then
    libc=musl
elif ldd --version 2>&1 | grep -qiE 'glibc|gnu libc|gnu c library'; then
    libc=glibc
elif ls /lib/ld-musl-*.so.1 >/dev/null 2>&1; then
    libc=musl
else
    libc=glibc
fi
os_name=$(awk -F= '/^PRETTY_NAME=/{gsub(/"/,"",$2); print $2; exit}' /etc/os-release 2>/dev/null || uname -sr)
uid=$(id -u 2>/dev/null || echo 1000)
if command -v tmux >/dev/null 2>&1; then
    keepalive=tmux
elif command -v systemctl >/dev/null 2>&1 && command -v loginctl >/dev/null 2>&1 && [ "$(loginctl show-user "$(id -un)" -p Linger --value 2>/dev/null)" = "yes" ]; then
    keepalive=systemd_user
elif command -v screen >/dev/null 2>&1; then
    keepalive=screen
else
    keepalive=none
fi
printf 'ARCH=%s\nLIBC=%s\nOS=%s\nUID=%s\nKEEPALIVE=%s\n' "$arch" "$libc" "$os_name" "$uid" "$keepalive"
"#;

const NODE_METRICS_SCRIPT: &str = r#"
echo "===STAT1==="
grep '^cpu' /proc/stat 2>/dev/null
echo "===NET1==="
cat /proc/net/dev 2>/dev/null
sleep 0.25
echo "===STAT2==="
grep '^cpu' /proc/stat 2>/dev/null
echo "===NET2==="
cat /proc/net/dev 2>/dev/null
echo "===MEM==="
cat /proc/meminfo 2>/dev/null
echo "===DISK==="
df -Pk "$HOME" 2>/dev/null | tail -n 1
"#;

pub(crate) async fn probe_host_environment(
    session: &VpsSession,
) -> Result<VpsHostProbeInfo> {
    let output = session
        .exec_bounded(HOST_PROBE_SCRIPT, PROBE_TIMEOUT)
        .await?;
    let mut map = HashMap::<String, String>::new();
    for line in output.stdout.lines() {
        if let Some((k, v)) = line.split_once('=') {
            map.insert(k.trim().to_string(), v.trim().to_string());
        }
    }

    let raw_arch = map.get("ARCH").map(String::as_str).unwrap_or("unknown");
    let arch = match raw_arch {
        "x86_64" | "amd64" => "x86_64".to_string(),
        "aarch64" | "arm64" => "aarch64".to_string(),
        other => other.to_string(),
    };
    let libc = map
        .get("LIBC")
        .cloned()
        .unwrap_or_else(|| "glibc".to_string());
    let os_pretty_name = map
        .get("OS")
        .cloned()
        .unwrap_or_else(|| "Linux".to_string());
    let uid = map
        .get("UID")
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(1000);
    let keepalive_backend = map
        .get("KEEPALIVE")
        .map(|v| VpsKeepaliveBackend::parse(v))
        .unwrap_or(VpsKeepaliveBackend::None);

    Ok(VpsHostProbeInfo {
        arch,
        libc,
        os_pretty_name,
        keepalive_backend,
        is_root: uid == 0,
    })
}

pub(crate) async fn collect_node_metrics(
    node_id: &str,
    session: &VpsSession,
) -> Result<VpsNodeMetrics> {
    let output = session
        .exec_bounded(NODE_METRICS_SCRIPT, METRICS_TIMEOUT)
        .await?;
    parse_node_metrics_output(node_id, &output.stdout)
}

pub(crate) fn parse_node_metrics_output(
    node_id: &str,
    raw: &str,
) -> Result<VpsNodeMetrics> {
    let mut sections: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut current: Option<&str> = None;

    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(tag) = trimmed
            .strip_prefix("===")
            .and_then(|s| s.strip_suffix("==="))
        {
            current = Some(tag);
            continue;
        }
        if let Some(key) = current {
            sections.entry(key).or_default().push(line);
        }
    }

    let stat1 = parse_proc_stat(
        sections.get("STAT1").map(Vec::as_slice).unwrap_or(&[]),
    );
    let stat2 = parse_proc_stat(
        sections.get("STAT2").map(Vec::as_slice).unwrap_or(&[]),
    );

    let cpu_total_percent = stat1
        .get("cpu")
        .zip(stat2.get("cpu"))
        .map(|(a, b)| cpu_percent_delta(*a, *b))
        .unwrap_or(0.0);

    let mut cpu_max_core_percent: f32 = 0.0;
    let mut cpu_core_count: u32 = 0;
    for (name, after) in &stat2 {
        if name == "cpu" || !name.starts_with("cpu") {
            continue;
        }
        cpu_core_count += 1;
        if let Some(before) = stat1.get(name) {
            let pct = cpu_percent_delta(*before, *after);
            if pct > cpu_max_core_percent {
                cpu_max_core_percent = pct;
            }
        }
    }

    let (mem_total_bytes, mem_used_bytes, swap_total_bytes, swap_used_bytes) =
        parse_meminfo(sections.get("MEM").map(Vec::as_slice).unwrap_or(&[]));

    let (disk_mount, disk_total_bytes, disk_available_bytes) =
        parse_df_pk(sections.get("DISK").map(Vec::as_slice).unwrap_or(&[]));

    let disk_low_warning = disk_total_bytes > 0
        && (disk_available_bytes < DISK_LOW_BYTES_THRESHOLD
            || (disk_available_bytes as f64 / disk_total_bytes as f64)
                < DISK_LOW_RATIO_THRESHOLD);

    let (rx1, tx1) =
        parse_net_dev(sections.get("NET1").map(Vec::as_slice).unwrap_or(&[]));
    let (rx2, tx2) =
        parse_net_dev(sections.get("NET2").map(Vec::as_slice).unwrap_or(&[]));
    // Samples are ~0.25s apart -> multiply delta by 4 for bytes/sec.
    let net_rx_bytes_per_sec = rx2.saturating_sub(rx1).saturating_mul(4);
    let net_tx_bytes_per_sec = tx2.saturating_sub(tx1).saturating_mul(4);

    if mem_total_bytes == 0 && cpu_core_count == 0 {
        return Err(ErrorKind::OtherError(
            "Unable to parse Linux host performance metrics from /proc"
                .to_string(),
        )
        .as_error());
    }

    Ok(VpsNodeMetrics {
        node_id: node_id.to_string(),
        collected_at: Utc::now().timestamp(),
        cpu_total_percent,
        cpu_max_core_percent,
        cpu_core_count,
        mem_total_bytes,
        mem_used_bytes,
        swap_total_bytes,
        swap_used_bytes,
        disk_mount,
        disk_total_bytes,
        disk_available_bytes,
        disk_low_warning,
        net_rx_bytes_per_sec,
        net_tx_bytes_per_sec,
    })
}

fn parse_proc_stat(lines: &[&str]) -> HashMap<String, (u64, u64)> {
    let mut out = HashMap::new();
    for line in lines {
        let mut parts = line.split_whitespace();
        let Some(name) = parts.next() else { continue };
        let vals: Vec<u64> = parts.filter_map(|p| p.parse().ok()).collect();
        if vals.len() < 4 {
            continue;
        }
        let idle = vals[3].saturating_add(vals.get(4).copied().unwrap_or(0));
        let total: u64 = vals.iter().copied().sum();
        out.insert(name.to_string(), (idle, total));
    }
    out
}

fn cpu_percent_delta(before: (u64, u64), after: (u64, u64)) -> f32 {
    let total_delta = after.1.saturating_sub(before.1);
    let idle_delta = after.0.saturating_sub(before.0);
    if total_delta == 0 {
        return 0.0;
    }
    let busy = total_delta.saturating_sub(idle_delta);
    ((busy as f64 / total_delta as f64) * 100.0).clamp(0.0, 100.0) as f32
}

fn parse_meminfo(lines: &[&str]) -> (u64, u64, u64, u64) {
    let mut vals: HashMap<&str, u64> = HashMap::new();
    for line in lines {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        if let Some(kb) = rest
            .split_whitespace()
            .next()
            .and_then(|v| v.parse::<u64>().ok())
        {
            vals.insert(key.trim(), kb.saturating_mul(1024));
        }
    }
    let mem_total = vals.get("MemTotal").copied().unwrap_or(0);
    let mem_avail = vals.get("MemAvailable").copied().unwrap_or_else(|| {
        vals.get("MemFree")
            .copied()
            .unwrap_or(0)
            .saturating_add(vals.get("Buffers").copied().unwrap_or(0))
            .saturating_add(vals.get("Cached").copied().unwrap_or(0))
    });
    let mem_used = mem_total.saturating_sub(mem_avail);
    let swap_total = vals.get("SwapTotal").copied().unwrap_or(0);
    let swap_free = vals.get("SwapFree").copied().unwrap_or(0);
    let swap_used = swap_total.saturating_sub(swap_free);
    (mem_total, mem_used, swap_total, swap_used)
}

fn parse_df_pk(lines: &[&str]) -> (String, u64, u64) {
    let Some(line) = lines.iter().rev().find(|l| !l.trim().is_empty()) else {
        return ("/".to_string(), 0, 0);
    };
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() < 6 {
        return ("/".to_string(), 0, 0);
    }
    let total_kb = parts[1].parse::<u64>().unwrap_or(0);
    let avail_kb = parts[3].parse::<u64>().unwrap_or(0);
    let mount = parts[5].to_string();
    (
        mount,
        total_kb.saturating_mul(1024),
        avail_kb.saturating_mul(1024),
    )
}

fn parse_net_dev(lines: &[&str]) -> (u64, u64) {
    let mut rx_total: u64 = 0;
    let mut tx_total: u64 = 0;
    for line in lines {
        let Some((iface, rest)) = line.split_once(':') else {
            continue;
        };
        let iface = iface.trim();
        if iface == "lo" || iface.is_empty() {
            continue;
        }
        let cols: Vec<u64> = rest
            .split_whitespace()
            .filter_map(|v| v.parse().ok())
            .collect();
        if cols.len() >= 9 {
            rx_total = rx_total.saturating_add(cols[0]);
            tx_total = tx_total.saturating_add(cols[8]);
        }
    }
    (rx_total, tx_total)
}
