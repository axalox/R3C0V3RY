//! Affichage des tailles et des dates.

pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["Kio", "Mio", "Gio", "Tio"];
    if bytes < 1024 {
        return format!("{bytes} o");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// Date UTC d'un FILETIME (algorithme « civil from days » de H. Hinnant).
pub fn date(filetime: u64) -> String {
    const TICKS_PER_DAY: u64 = 864_000_000_000;
    const DAYS_1601_TO_1970: i64 = 134_774;
    if filetime == 0 {
        return "—".into();
    }
    let z = (filetime / TICKS_PER_DAY) as i64 - DAYS_1601_TO_1970 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{day:02}/{month:02}/{year}")
}

/// FILETIME d'une date DOS (FAT, exFAT), prise telle quelle ; 0 si invalide.
pub fn dos_to_filetime(date: u16, time: u16) -> u64 {
    let year = i64::from(date >> 9) + 1980;
    let month = i64::from(date >> 5 & 0x0F);
    let day = i64::from(date & 0x1F);
    if !(1..=12).contains(&month) || day == 0 {
        return 0;
    }
    // « days from civil » de H. Hinnant, compté depuis le 01/01/1601.
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468 + 134_774;
    let seconds = u64::from(time >> 11) * 3600
        + u64::from(time >> 5 & 0x3F) * 60
        + u64::from(time & 0x1F) * 2;
    (days as u64 * 86_400 + seconds) * 10_000_000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_sizes_and_dates() {
        assert_eq!(size(512), "512 o");
        assert_eq!(size(1536), "1.5 Kio");
        assert_eq!(date(116_444_736_000_000_000), "01/01/1970");
        assert_eq!(date(0), "—");
        // 30/12/2026 au format DOS.
        let dos = (2026 - 1980) << 9 | 12 << 5 | 30;
        assert_eq!(date(dos_to_filetime(dos, 0)), "30/12/2026");
        assert_eq!(dos_to_filetime(0, 0), 0);
    }
}
