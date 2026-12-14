//! Print the class id and `m_Name` of every object in the bundles given on the command line.

use anyhow::{Context, Result};
use unity_asset_io::{Bundle, Val};

fn main() -> Result<()> {
    for path in std::env::args().skip(1) {
        let b = Bundle::open(&path).with_context(|| format!("opening {path}"))?;
        let f = &b.files()[0];
        println!("== {path} ({} objects)", f.objects().len());
        for o in f.objects() {
            let v = f.read_object(o)?;
            let name = if let Val::Obj(fields) = &v {
                fields.iter().find_map(|(n, x)| match (n.as_str(), x) {
                    ("m_Name", Val::Str(s)) => Some(s.clone()),
                    _ => None,
                })
            } else {
                None
            };
            println!("  class {:3} name {:?}", o.class_id, name);
        }
    }
    Ok(())
}
