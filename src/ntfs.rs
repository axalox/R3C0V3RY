//! Analyse des structures NTFS. Aucune E/S ici : tout entre sous forme d'octets.

/// Pas des « fixups » d'un enregistrement MFT, fixe quel que soit le secteur.
use crate::le::{bytes, u8_at, u16_at, u32_at, u64_at};

const FIXUP_STRIDE: usize = 512;
const ATTR_ATTRIBUTE_LIST: u32 = 0x20;
const ATTR_REPARSE_POINT: u32 = 0xC0;
const REPARSE_WOF: u32 = 0x8000_0017;
const ATTR_FILE_NAME: u32 = 0x30;
const ATTR_DATA: u32 = 0x80;
const ATTR_END: u32 = 0xFFFF_FFFF;
/// Compressé (0x0001) ou chiffré (0x4000) : octets bruts inexploitables.
const UNSUPPORTED_DATA_FLAGS: u16 = 0x0001 | 0x4000;
const NAMESPACE_DOS: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Boot {
    pub sector_size: u64,
    pub cluster_size: u64,
    pub total_clusters: u64,
    pub mft_lcn: u64,
    pub record_size: usize,
}

pub fn parse_boot(b: &[u8]) -> Option<Boot> {
    if b.get(3..11)? != b"NTFS    " {
        return None;
    }
    let sector_size = u64::from(u16_at(b, 0x0B)?);
    if !sector_size.is_power_of_two() || !(512..=4096).contains(&sector_size) {
        return None;
    }
    let raw = u8_at(b, 0x0D)?;
    // Au-delà de 0x80, la valeur est un exposant négatif (grands clusters).
    let sectors_per_cluster = if raw > 0x80 {
        1u64.checked_shl(256 - u32::from(raw))?
    } else {
        u64::from(raw)
    };
    let cluster_size = sector_size.checked_mul(sectors_per_cluster)?;
    if !cluster_size.is_power_of_two() || cluster_size > 2 << 20 {
        return None;
    }
    let record_raw = u8_at(b, 0x40)? as i8;
    let record_size = if record_raw < 0 {
        1u64.checked_shl(u32::from(record_raw.unsigned_abs()))?
    } else {
        (record_raw as u64).checked_mul(cluster_size)?
    };
    if !(512..=65536).contains(&record_size) || !record_size.is_power_of_two() {
        return None;
    }
    Some(Boot {
        sector_size,
        cluster_size,
        total_clusters: u64_at(b, 0x28)? / sectors_per_cluster,
        mft_lcn: u64_at(b, 0x30)?,
        record_size: record_size as usize,
    })
}

/// Suite de clusters ; `lcn` vaut `None` pour un trou (fichier creux).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Run {
    pub lcn: Option<u64>,
    pub len: u64,
}

pub fn decode_runs(b: &[u8]) -> Option<Vec<Run>> {
    let mut runs = Vec::new();
    let mut pos = 0;
    let mut lcn: i64 = 0;
    loop {
        let header = u8_at(b, pos)?;
        if header == 0 {
            return Some(runs);
        }
        let len_size = usize::from(header & 0x0F);
        let off_size = usize::from(header >> 4);
        if len_size == 0 || len_size > 8 || off_size > 8 {
            return None;
        }
        pos += 1;
        let mut raw = [0u8; 8];
        raw[..len_size].copy_from_slice(b.get(pos..pos + len_size)?);
        let len = u64::from_le_bytes(raw);
        pos += len_size;
        let start = if off_size == 0 {
            None
        } else {
            let field = b.get(pos..pos + off_size)?;
            // Décalage signé, relatif au run précédent : extension de signe.
            let fill = if field[off_size - 1] & 0x80 != 0 {
                0xFF
            } else {
                0
            };
            let mut raw = [fill; 8];
            raw[..off_size].copy_from_slice(field);
            lcn = lcn.checked_add(i64::from_le_bytes(raw))?;
            pos += off_size;
            Some(u64::try_from(lcn).ok()?)
        };
        runs.push(Run { lcn: start, len });
    }
}

/// Remet en place les deux derniers octets de chaque bloc de 512.
/// Échoue si l'enregistrement est incohérent (écriture interrompue, corruption).
pub fn apply_fixups(record: &[u8]) -> Option<Vec<u8>> {
    if record.get(0..4)? != b"FILE" {
        return None;
    }
    let usa_off = usize::from(u16_at(record, 4)?);
    let count = usize::from(u16_at(record, 6)?);
    let usn: [u8; 2] = bytes(record, usa_off)?;
    let mut out = record.to_vec();
    for i in 1..count {
        let end = i * FIXUP_STRIDE - 2;
        if bytes::<2>(record, end)? != usn {
            return None;
        }
        let original: [u8; 2] = bytes(record, usa_off + i * 2)?;
        out[end..end + 2].copy_from_slice(&original);
    }
    Some(out)
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileName {
    pub name: String,
    pub parent: u64,
    /// FILETIME Windows (intervalles de 100 ns depuis 1601).
    pub modified: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Data {
    Resident(Vec<u8>),
    NonResident {
        runs: Vec<Run>,
        size: u64,
        initialized: u64,
    },
    Unsupported {
        size: u64,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub in_use: bool,
    pub is_dir: bool,
    pub sequence: u16,
    /// Différent de zéro pour un enregistrement d'extension.
    pub base: u64,
    pub name: Option<FileName>,
    pub data: Option<Data>,
    pub has_attribute_list: bool,
    /// Suite du contenu, pour un fichier décrit sur plusieurs enregistrements :
    /// premier cluster virtuel et plages.
    pub fragments: Vec<(u64, Vec<Run>)>,
    /// Numéro que l'enregistrement se donne lui-même (NTFS 3.1).
    pub number: u32,
}

/// Référence MFT : 48 bits de numéro, 16 bits de séquence.
pub fn split_reference(reference: u64) -> (u64, u16) {
    (reference & 0x0000_FFFF_FFFF_FFFF, (reference >> 48) as u16)
}

fn parse_file_name(value: &[u8]) -> Option<(u8, FileName)> {
    let len = usize::from(u8_at(value, 0x40)?);
    let units: Vec<u16> = value
        .get(0x42..0x42 + len * 2)?
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    let file_name = FileName {
        name: String::from_utf16_lossy(&units),
        parent: u64_at(value, 0)?,
        modified: u64_at(value, 0x10)?,
    };
    Some((u8_at(value, 0x41)?, file_name))
}

fn resident_value(attr: &[u8]) -> Option<&[u8]> {
    let len = u32_at(attr, 0x10)? as usize;
    let off = usize::from(u16_at(attr, 0x14)?);
    attr.get(off..off.checked_add(len)?)
}

fn parse_data(attr: &[u8]) -> Option<Data> {
    let flags = u16_at(attr, 0x0C)?;
    if u8_at(attr, 8)? == 0 {
        let value = resident_value(attr)?;
        return Some(if flags & UNSUPPORTED_DATA_FLAGS != 0 {
            Data::Unsupported {
                size: value.len() as u64,
            }
        } else {
            Data::Resident(value.to_vec())
        });
    }
    // Seul le premier fragment (VCN 0) porte les tailles.
    if u64_at(attr, 0x10)? != 0 {
        return None;
    }
    let size = u64_at(attr, 0x30)?;
    if flags & UNSUPPORTED_DATA_FLAGS != 0 {
        return Some(Data::Unsupported { size });
    }
    let runs_off = usize::from(u16_at(attr, 0x20)?);
    Some(Data::NonResident {
        runs: decode_runs(attr.get(runs_off..)?)?,
        size,
        initialized: u64_at(attr, 0x38)?,
    })
}

/// Morceau d'un contenu non résident qui ne commence pas au début du fichier.
fn later_fragment(attr: &[u8]) -> Option<(u64, Vec<Run>)> {
    let first = u64_at(attr, 0x10)?;
    if u8_at(attr, 8)? == 0 || first == 0 {
        return None;
    }
    let runs = usize::from(u16_at(attr, 0x20)?);
    Some((first, decode_runs(attr.get(runs..)?)?))
}

pub fn parse_record(raw: &[u8]) -> Option<Record> {
    let rec = apply_fixups(raw)?;
    let flags = u16_at(&rec, 0x16)?;
    let mut record = Record {
        in_use: flags & 1 != 0,
        is_dir: flags & 2 != 0,
        sequence: u16_at(&rec, 0x10)?,
        base: u64_at(&rec, 0x20)?,
        name: None,
        data: None,
        has_attribute_list: false,
        fragments: Vec::new(),
        number: u32_at(&rec, 0x2C)?,
    };
    let mut best_namespace = None;
    let mut compressed_by_windows = false;
    let mut off = usize::from(u16_at(&rec, 0x14)?);
    while let Some(kind) = u32_at(&rec, off) {
        if kind == ATTR_END {
            break;
        }
        let len = u32_at(&rec, off + 4)? as usize;
        if len < 16 {
            return None;
        }
        let attr = rec.get(off..off.checked_add(len)?)?;
        match kind {
            ATTR_ATTRIBUTE_LIST => record.has_attribute_list = true,
            ATTR_FILE_NAME => {
                if let Some((namespace, name)) = resident_value(attr).and_then(parse_file_name) {
                    // Le nom long l'emporte sur l'alias DOS 8.3.
                    if best_namespace.is_none() || best_namespace == Some(NAMESPACE_DOS) {
                        best_namespace = Some(namespace);
                        record.name = Some(name);
                    }
                }
            }
            // Attribut $DATA sans nom = contenu principal (pas un flux alternatif).
            ATTR_DATA if u8_at(attr, 9)? == 0 => match later_fragment(attr) {
                Some(fragment) => record.fragments.push(fragment),
                None => record.data = parse_data(attr).or(record.data),
            },
            ATTR_REPARSE_POINT => {
                compressed_by_windows |= resident_value(attr)
                    .and_then(|v| u32_at(v, 0))
                    .is_some_and(|tag| tag == REPARSE_WOF);
            }
            _ => {}
        }
        off += len;
    }
    // Le flux principal d'un fichier « WOF » n'est qu'un trou : des zéros.
    if compressed_by_windows && let Some(Data::NonResident { size, .. }) = record.data {
        record.data = Some(Data::Unsupported { size });
    }
    Some(record)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_positive_negative_and_sparse_runs() {
        // 3 clusters à 100, trou de 2, puis 1 cluster à 90 (delta -10).
        let runs = decode_runs(&[0x11, 3, 100, 0x01, 2, 0x11, 1, 0xF6, 0]).unwrap();
        assert_eq!(
            runs,
            vec![
                Run {
                    lcn: Some(100),
                    len: 3
                },
                Run { lcn: None, len: 2 },
                Run {
                    lcn: Some(90),
                    len: 1
                },
            ]
        );
    }

    #[test]
    fn rejects_truncated_or_negative_runs() {
        assert_eq!(decode_runs(&[0x11, 3]), None);
        assert_eq!(decode_runs(&[0x11, 1, 0xFF, 0]), None);
        assert_eq!(decode_runs(&[0x19, 1]), None);
    }

    #[test]
    fn rejects_torn_record() {
        let mut rec = vec![0u8; 1024];
        rec[..4].copy_from_slice(b"FILE");
        rec[4] = 0x30;
        rec[6] = 3;
        rec[0x30] = 7;
        assert_eq!(apply_fixups(&rec), None);
    }

    #[test]
    fn rejects_garbage_without_panicking() {
        assert_eq!(parse_record(&[0xFF; 1024]), None);
        assert_eq!(parse_record(b"FILE"), None);
        assert_eq!(parse_boot(&[0; 16]), None);
        assert_eq!(parse_boot(&[0; 512]), None);
    }
}
