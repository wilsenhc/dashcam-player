use std::fs;
use std::path::Path;

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Device {
    pub source: String,
    pub mount: String,
}

#[derive(Debug, Serialize)]
pub struct DevicesOutput {
    pub devices: Vec<Device>,
}

fn decode_mount_field(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 3 < bytes.len() {
            let oct = &s[i + 1..i + 4];
            if let Ok(v) = u8::from_str_radix(oct, 8)
                && v.is_ascii()
                && v != 0
            {
                out.push(v as char);
                i += 4;
                continue;
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn read_removable(sys_root: &Path, dev_name: &str) -> bool {
    let read_flag = |name: &str| {
        fs::read_to_string(sys_root.join("class/block").join(name).join("removable"))
            .map(|s| s.trim() == "1")
            .unwrap_or(false)
    };
    if read_flag(dev_name) {
        return true;
    }
    // Partitions: sdb1 -> sdb; nvme0n1p2 -> nvme0n1; mmcblk0p1 -> mmcblk0.
    let parent = if let Some((base, _)) = dev_name.rsplit_once('p')
        && base.bytes().last().is_some_and(|b| b.is_ascii_digit())
        && dev_name[base.len() + 1..]
            .bytes()
            .all(|b| b.is_ascii_digit())
        && !dev_name[base.len() + 1..].is_empty()
    {
        Some(base.to_string())
    } else {
        let trimmed = dev_name.trim_end_matches(|c: char| c.is_ascii_digit());
        (!trimmed.is_empty() && trimmed.len() < dev_name.len()).then(|| trimmed.to_string())
    };
    parent.is_some_and(|p| read_flag(&p))
}

/// Lists mounted removable block-device filesystems from a `/proc/mounts`-style file and a sysfs root.
pub fn list_removable(sys_root: &Path, mounts_file: &Path) -> Result<Vec<Device>, String> {
    let text = fs::read_to_string(mounts_file)
        .map_err(|e| format!("cannot read {}: {e}", mounts_file.display()))?;
    let mut devices = Vec::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 2 {
            continue;
        }
        let source = decode_mount_field(fields[0]);
        let Some(dev_name) = source.strip_prefix("/dev/") else {
            continue;
        };
        if dev_name.contains('/') {
            continue;
        }
        if !read_removable(sys_root, dev_name) {
            continue;
        }
        let mount = decode_mount_field(fields[1]);
        if mount == "/" {
            continue;
        }
        devices.push(Device { source, mount });
    }
    devices.sort_by(|a, b| a.mount.cmp(&b.mount));
    devices.dedup_by(|a, b| a.mount == b.mount);
    Ok(devices)
}

/// Lists removable drives from the real system (`/sys` and `/proc/mounts`).
pub fn system_removable() -> Result<Vec<Device>, String> {
    list_removable(Path::new("/sys"), Path::new("/proc/mounts"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_octal_mount_escapes() {
        assert_eq!(
            decode_mount_field("/media/demo/My\\040Card"),
            "/media/demo/My Card"
        );
        assert_eq!(decode_mount_field("/media/demo/plain"), "/media/demo/plain");
    }

    #[test]
    fn finds_partition_parent_removable_flag() {
        let root = std::env::temp_dir().join(format!("dashcam-devices-{}", std::process::id()));
        let sys = root.join("sys");
        let block = sys.join("class/block");
        fs::create_dir_all(block.join("sdb")).unwrap();
        fs::create_dir_all(block.join("sda")).unwrap();
        fs::create_dir_all(block.join("nvme0n1")).unwrap();
        fs::write(block.join("sdb/removable"), "1\n").unwrap();
        fs::write(block.join("sda/removable"), "0\n").unwrap();
        fs::write(block.join("nvme0n1/removable"), "0\n").unwrap();
        let mounts = root.join("mounts");
        fs::write(
            &mounts,
            "/dev/sdb1 /media/demo/PELSEE vfat rw 0 0\n\
             /dev/sda1 /media/demo/OTHER ext4 rw 0 0\n\
             /dev/nvme0n1p2 / ext4 rw 0 0\n\
             proc /proc proc rw 0 0\n",
        )
        .unwrap();
        let found = list_removable(&sys, &mounts).unwrap();
        assert_eq!(
            found,
            vec![Device {
                source: "/dev/sdb1".to_string(),
                mount: "/media/demo/PELSEE".to_string()
            }]
        );
        let _ = fs::remove_dir_all(&root);
    }
}
