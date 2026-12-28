//! `.cube` colour LUTs for the Apply LUT filter (H23).
//!
//! The file is parsed completely and a canonical text is stored, so libobs'
//! `clut_filter` only ever opens bytes this module produced: a size line, the
//! domain and exactly the declared number of finite rows.
use super::*;

/// Largest table OBS users commonly ship (65³); bounds memory to ~2 MiB of
/// half floats on the GPU.
pub const MAX_3D_SIZE: u32 = 65;
pub const MAX_1D_SIZE: u32 = 65_536;
const MAX_CUBE_BYTES: usize = 16 * 1024 * 1024;

/// Cheap content sniff used only to choose the strict parser below.
pub(super) fn looks_like_cube(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(64 * 1024)];
    !head.contains(&0)
        && (head.windows(11).any(|w| w == b"LUT_3D_SIZE")
            || head.windows(11).any(|w| w == b"LUT_1D_SIZE"))
}
fn triple<'a>(mut fields: impl Iterator<Item = &'a str>) -> anyhow::Result<[f32; 3]> {
    let mut values = [0_f32; 3];
    for value in &mut values {
        *value = fields
            .next()
            .and_then(|f| f.parse::<f32>().ok())
            .filter(|v| v.is_finite())
            .context("ASSET_LUT_INVALID: three finite numbers required")?;
    }
    ensure!(
        fields.next().is_none(),
        "ASSET_LUT_INVALID: unexpected extra field"
    );
    Ok(values)
}
pub(super) fn sanitize_cube(bytes: &[u8]) -> anyhow::Result<(Asset, Vec<u8>)> {
    ensure!(bytes.len() <= MAX_CUBE_BYTES, "ASSET_SIZE_LIMIT");
    let text = std::str::from_utf8(bytes)
        .ok()
        .filter(|t| t.is_ascii())
        .context("ASSET_LUT_INVALID: ASCII text required")?;
    let (mut size_1d, mut size_3d) = (None, None);
    let (mut domain_min, mut domain_max) = ([0_f32; 3], [1_f32; 3]);
    let mut rows: Vec<[f32; 3]> = vec![];
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split_ascii_whitespace();
        let first = fields.next().expect("non-empty line");
        let header = rows.is_empty();
        let size = |fields: &mut dyn Iterator<Item = &str>, max: u32| -> anyhow::Result<u32> {
            let value = fields
                .next()
                .and_then(|f| f.parse::<u32>().ok())
                .filter(|n| (2..=max).contains(n))
                .context("ASSET_LUT_LIMIT: unsupported table size")?;
            ensure!(fields.next().is_none(), "ASSET_LUT_INVALID");
            Ok(value)
        };
        match first {
            "TITLE" => ensure!(header, "ASSET_LUT_INVALID: metadata after data"),
            "LUT_1D_SIZE" => {
                ensure!(header && size_1d.is_none(), "ASSET_LUT_INVALID");
                size_1d = Some(size(&mut fields, MAX_1D_SIZE)?);
            }
            "LUT_3D_SIZE" => {
                ensure!(header && size_3d.is_none(), "ASSET_LUT_INVALID");
                size_3d = Some(size(&mut fields, MAX_3D_SIZE)?);
            }
            "DOMAIN_MIN" => {
                ensure!(header, "ASSET_LUT_INVALID: metadata after data");
                domain_min = triple(fields)?;
            }
            "DOMAIN_MAX" => {
                ensure!(header, "ASSET_LUT_INVALID: metadata after data");
                domain_max = triple(fields)?;
            }
            // libobs ignores input ranges; accepting them would silently
            // render a different grade than the file describes.
            keyword
                if keyword
                    .bytes()
                    .next()
                    .is_some_and(|b| b.is_ascii_alphabetic()) =>
            {
                bail!("ASSET_LUT_UNSUPPORTED: keyword {keyword}")
            }
            _ => {
                ensure!(
                    rows.len() < MAX_3D_SIZE.pow(3) as usize,
                    "ASSET_LUT_LIMIT: too many rows"
                );
                rows.push(triple(std::iter::once(first).chain(fields))?);
            }
        }
    }
    let (size, dimension, expected) = match (size_1d, size_3d) {
        (Some(n), None) => (n, 1, n as usize),
        (None, Some(n)) => (n, 3, (n as usize).pow(3)),
        _ => bail!("ASSET_LUT_INVALID: exactly one of LUT_1D_SIZE or LUT_3D_SIZE required"),
    };
    ensure!(
        rows.len() == expected,
        "ASSET_LUT_INVALID: {} rows found, {expected} declared",
        rows.len()
    );
    ensure!(
        (0..3).all(|i| domain_min[i] < domain_max[i]
            && domain_min[i].abs() <= 1024.
            && domain_max[i].abs() <= 1024.),
        "ASSET_LUT_INVALID: domain"
    );
    let mut canonical = String::with_capacity(64 + rows.len() * 30);
    use std::fmt::Write as _;
    let _ = writeln!(
        canonical,
        "LUT_{dimension}D_SIZE {size}\nDOMAIN_MIN {} {} {}\nDOMAIN_MAX {} {} {}",
        domain_min[0], domain_min[1], domain_min[2], domain_max[0], domain_max[1], domain_max[2]
    );
    for [r, g, b] in &rows {
        let _ = writeln!(canonical, "{r} {g} {b}");
    }
    Ok((
        Asset {
            id: String::new(),
            kind: AssetKind::Lut,
            // A LUT has no pixels: width is the table size, height its dimension.
            width: size,
            height: dimension,
            bytes: 0,
            sha256: String::new(),
            duration_ms: None,
            has_audio: false,
        },
        canonical.into_bytes(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(n: u32) -> String {
        let mut text = format!("TITLE \"identity\"\n# comment\nLUT_3D_SIZE {n}\n\n");
        let step = |i: u32| i as f32 / (n - 1) as f32;
        for b in 0..n {
            for g in 0..n {
                for r in 0..n {
                    text += &format!("{:.6} {:.6} {:.6}\r\n", step(r), step(g), step(b));
                }
            }
        }
        text
    }

    #[test]
    fn cube_is_parsed_strictly_and_stored_canonically() {
        let (asset, canonical) = sanitize_cube(identity(4).as_bytes()).unwrap();
        assert_eq!(
            (asset.kind, asset.width, asset.height),
            (AssetKind::Lut, 4, 3)
        );
        let text = String::from_utf8(canonical.clone()).unwrap();
        assert!(text.starts_with("LUT_3D_SIZE 4\nDOMAIN_MIN 0 0 0\nDOMAIN_MAX 1 1 1\n0 0 0\n"));
        assert_eq!(text.lines().count(), 3 + 64);
        assert!(!text.contains("TITLE") && !text.contains('#') && !text.contains('\r'));
        // Canonical output is a fixed point: importing it again changes nothing.
        assert_eq!(sanitize_cube(&canonical).unwrap().1, canonical);
        assert!(looks_like_cube(identity(2).as_bytes()));
        assert!(!looks_like_cube(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"));

        let one = "LUT_1D_SIZE 3\nDOMAIN_MIN 0 0 0\nDOMAIN_MAX 2 2 2\n0 0 0\n0.5 0.5 0.5\n1 1 1\n";
        let (asset, canonical) = sanitize_cube(one.as_bytes()).unwrap();
        assert_eq!((asset.width, asset.height), (3, 1));
        assert!(
            String::from_utf8(canonical)
                .unwrap()
                .contains("DOMAIN_MAX 2 2 2")
        );
    }

    #[test]
    fn catalog_imports_cube_by_content_and_resolves_a_managed_cube_file() {
        let fixture = super::super::tests::Fixture::new();
        let catalog = fixture.catalog();
        // The native picker stages files without their extension.
        for name in ["grade.cube", "picked-1-2"] {
            std::fs::write(fixture.0.join("imports").join(name), identity(3)).unwrap();
        }
        let asset = catalog.import("picked-1-2").unwrap();
        assert_eq!(
            (asset.kind, asset.width, asset.height),
            (AssetKind::Lut, 3, 3)
        );
        assert_eq!(catalog.import("grade.cube").unwrap(), asset);
        let path = catalog.resolve(&asset.id).unwrap();
        assert_eq!(path.extension().unwrap(), "cube");
        let stored = std::fs::read(&path).unwrap();
        assert_eq!(stored, sanitize_cube(identity(3).as_bytes()).unwrap().1);
        assert_eq!(fixture.catalog().list().unwrap(), [asset]);
        // A broken table never becomes a record.
        std::fs::write(
            fixture.0.join("imports").join("broken.cube"),
            "LUT_3D_SIZE 3\n0 0 0\n",
        )
        .unwrap();
        assert!(catalog.import("broken.cube").is_err());
        assert_eq!(catalog.list().unwrap().len(), 1);
    }

    #[test]
    fn malformed_unsupported_and_oversized_cubes_are_rejected() {
        let valid = identity(2);
        for (name, text) in [
            ("missing size", "0 0 0\n1 1 1\n".to_owned()),
            ("both sizes", format!("LUT_1D_SIZE 8\n{valid}")),
            (
                "row shortfall",
                valid.replacen("1.000000 1.000000 1.000000", "", 1),
            ),
            ("extra row", format!("{valid}0 0 0\n")),
            (
                "four fields",
                valid.replacen("0.000000 0.000000 0.000000", "0 0 0 0", 1),
            ),
            (
                "nan",
                valid.replacen("0.000000 0.000000 0.000000", "nan 0 0", 1),
            ),
            (
                "infinite",
                valid.replacen("0.000000 0.000000 0.000000", "inf 0 0", 1),
            ),
            ("size too large", "LUT_3D_SIZE 66\n".to_owned()),
            ("size too small", "LUT_3D_SIZE 1\n0 0 0\n".to_owned()),
            ("input range", format!("LUT_3D_INPUT_RANGE 0 1\n{valid}")),
            ("unknown keyword", format!("EXEC /bin/sh\n{valid}")),
            ("metadata after data", format!("{valid}DOMAIN_MAX 2 2 2\n")),
            (
                "inverted domain",
                format!("DOMAIN_MIN 1 1 1\nDOMAIN_MAX 0 0 0\n{valid}"),
            ),
            ("non ascii", format!("# ñ\n{valid}")),
        ] {
            assert!(sanitize_cube(text.as_bytes()).is_err(), "{name}");
        }
        assert!(sanitize_cube(&vec![b'#'; MAX_CUBE_BYTES + 1]).is_err());
        assert!(sanitize_cube(b"LUT_3D_SIZE 2\n\0").is_err());
    }
}
