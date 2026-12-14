//! Print the type-tree nodes of one class snapshot, optionally filtered by name.

use std::process::ExitCode;
use unity_asset_retarget::trees;
use unity_asset_retarget::version::Version;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let (Some(class), Some(version)) = (args.next(), args.next()) else {
        eprintln!("usage: tree_dump <class id> <2019|2022> [name filter]");
        return ExitCode::from(2);
    };
    let Some(class_id) = class.parse::<i32>().ok() else {
        return ExitCode::from(2);
    };
    let version = match version.as_str() {
        "2019" => Version::V2019,
        _ => Version::V2022,
    };
    let Ok(tree) = trees::tree(version, class_id) else {
        return ExitCode::from(1);
    };
    let filter = args.next();
    for node in tree.nodes() {
        if let Some(f) = &filter {
            if !node.name.contains(f.as_str()) && !node.typ.contains(f.as_str()) {
                continue;
            }
        }
        println!(
            "{}{} {} [{}] flags={} size={}",
            "  ".repeat(usize::from(node.level)),
            node.typ,
            node.name,
            node.index,
            node.type_flags,
            node.byte_size
        );
    }
    ExitCode::SUCCESS
}
