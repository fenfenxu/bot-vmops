use std::{collections::HashMap, path::Path};

/// Linux diskstats counters are expressed in 512-byte sectors, not device blocks.
/// Other platforms and unidentifiable/virtual devices report unavailable.
pub fn read_counters() -> Option<HashMap<String, (u64, u64)>> {
    #[cfg(target_os = "linux")]
    {
        use std::io::Read;
        let mut data = String::new();
        std::fs::File::open("/proc/diskstats")
            .ok()?
            .take(1024 * 1024 + 1)
            .read_to_string(&mut data)
            .ok()?;
        if data.len() > 1024 * 1024 {
            return None;
        }
        Some(parse(&data))
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

pub fn device_name(name: &str) -> Option<String> {
    if !name.starts_with("/dev/") {
        return None;
    }
    let original = Path::new(name);
    let canonical = original.canonicalize().ok();
    let path = canonical.as_deref().unwrap_or(original);
    path.file_name()?.to_str().map(str::to_owned)
}

#[cfg(any(target_os = "linux", test))]
fn parse(data: &str) -> HashMap<String, (u64, u64)> {
    data.lines()
        .filter_map(|line| {
            let fields = line.split_whitespace().collect::<Vec<_>>();
            let name = fields.get(2)?;
            let read = fields.get(5)?.parse::<u64>().ok()?.checked_mul(512)?;
            let written = fields.get(9)?.parse::<u64>().ok()?.checked_mul(512)?;
            Some(((*name).to_owned(), (read, written)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sector_conversion_handles_extended_fields_and_bad_records() {
        let data = "8 0 sda 10 2 100 5 20 3 200 7 0 9 11 0 0 0\n8 1 sda1 1 0 2 0 1 0 3 0 0 0 0\nmalformed\n8 2 bad 1 0 NaN 0 1 0 3 0 0 0 0\n8 3 huge 1 0 18446744073709551615 0 1 0 3 0 0 0 0";
        let counters = parse(data);
        assert_eq!(counters.get("sda"), Some(&(51200, 102400)));
        assert_eq!(counters.get("sda1"), Some(&(1024, 1536)));
        assert_eq!(counters.len(), 2);
        assert_eq!(device_name("overlay"), None);
    }
}
