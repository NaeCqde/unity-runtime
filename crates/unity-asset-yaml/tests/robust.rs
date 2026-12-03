//! Malformed input must give `Err` (or a parse), never a panic.

use std::path::Path;

fn corpus() -> Vec<String> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .expect("fixtures")
        .map(|e| std::fs::read_to_string(e.expect("entry").path()).expect("utf-8"))
        .collect();
    v.push("%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &1\nGameObject:\n  a: [1, {b: \"x\\\"}, '\n  - c\n\td: |\n".into());
    v
}

#[test]
fn truncations_never_panic() {
    for text in corpus() {
        let step = (text.len() / 150).max(1);
        for cut in (0..text.len()).step_by(step) {
            if text.is_char_boundary(cut) {
                let _ = unity_asset_yaml::parse(&text[..cut]);
            }
        }
    }
}

#[test]
fn byte_mutations_never_panic() {
    const JUNK: &[char] = &[
        '{', '}', '[', ']', '"', '\'', ':', '-', '|', '>', '&', '*', '!', '#', '\t', ',', '\\', '%',
    ];
    for text in corpus() {
        let chars: Vec<char> = text.chars().collect();
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        for _ in 0..300 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let mut c = chars.clone();
            for k in 0..3 {
                let pos = ((seed >> (k * 16)) as usize) % c.len();
                c[pos] = JUNK[((seed >> (k * 8 + 3)) as usize) % JUNK.len()];
            }
            let _ = unity_asset_yaml::parse(&c.iter().collect::<String>());
        }
    }
}

#[test]
fn hostile_nesting_is_an_error() {
    let deep = format!(
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &1\nGameObject:\n  a: {}\n",
        "[".repeat(100_000)
    );
    assert!(unity_asset_yaml::parse(&deep).is_err());
    let mut block =
        String::from("%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &1\nGameObject:\n");
    for i in 0..5000 {
        block.push_str(&"  ".repeat(i + 1));
        block.push_str("k:\n");
    }
    assert!(unity_asset_yaml::parse(&block).is_err());
}

#[test]
fn non_unity_input_is_rejected() {
    for text in ["", "just text", "---\na: 1\n", "%YAML 1.1\n--- !u!1\n"] {
        let r = unity_asset_yaml::parse(text);
        if let Ok(docs) = r {
            assert!(docs.is_empty(), "{text:?}");
        }
    }
}
