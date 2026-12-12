use unity_asset_model::classes::animation_clip::AnimationClip;
use unity_asset_model::classes::transform::Transform;
use unity_asset_model::classes::game_object::GameObject;
use unity_asset_model::classes::ids;
use unity_asset_model::hash::crc32;
use unity_asset_model::object::Resolver;
use unity_asset_io::Bundle;
use std::collections::HashMap;

const POS: u32 = 0xF2B12447;
const ROT: u32 = 0x9DE15843;
const SCL: u32 = 0xC604F985;

fn main() -> anyhow::Result<()> {
    let path = std::env::args().nth(1).unwrap();
    let bytes = std::fs::read(&path)?;
    let bundle = Bundle::from_bytes(&bytes)?;
    let resolver = Resolver::new(&bundle);

    // Build (file,path_id) -> transform and gameobject name maps
    let mut go_name: HashMap<(usize,i64),String> = HashMap::new();
    let mut tr_father: HashMap<(usize,i64),(usize,i64)> = HashMap::new();
    let mut tr_of_go: HashMap<(usize,i64),(usize,i64)> = HashMap::new();
    for (f,e) in bundle.iter_objects() {
        let key=(f,e.path_id);
        if e.class_id==ids::GAME_OBJECT {
            if let Some(o)=resolver.find(f,e.path_id){ if let Ok(g)=o.typed::<GameObject>(){ go_name.insert(key,g.name); } }
        } else if e.class_id==ids::TRANSFORM || e.class_id==ids::RECT_TRANSFORM {
            if let Some(o)=resolver.find(f,e.path_id){ if let Ok(t)=o.typed::<Transform>(){
                tr_father.insert(key,(t.father.file_id as usize, t.father.path_id));
                if let Some(og)=resolver.resolve_opt(f,t.game_object){ tr_of_go.insert((f,og.path_id()),key); }
            }}
        }
    }
    // reconstruct path for a transform
    fn path_of(tr:(usize,i64), go_name:&HashMap<(usize,i64),String>, tr_father:&HashMap<(usize,i64),(usize,i64)>) -> Vec<String> {
        let mut parts=Vec::new();
        let mut cur=Some(tr);
        let mut guard=0;
        while let Some(c)=cur {
            guard+=1; if guard>200 {break;}
            if let Some(tgo)=tr_father.get(&c){ } // placeholder
            // find the gameobject of this transform
            cur=None;
            break;
        }
        parts
    }
    let _ = path_of;

    // Scan clips for m_Local* attributes
    let mut found=0;
    for (f,e) in bundle.iter_objects() {
        if e.class_id==ids::ANIMATION_CLIP {
            if let Some(o)=resolver.find(f,e.path_id){ if let Ok(clip)=o.typed::<AnimationClip>() {
                for b in &clip.binding.bindings {
                    if b.attribute==POS||b.attribute==ROT||b.attribute==SCL {
                        found+=1;
                        if found<=15 {
                            let which=if b.attribute==POS{"pos"}else if b.attribute==ROT{"rot"}else{"scl"};
                            println!("CLIP {} attr={} path={:08x} typeID={}", clip.name, which, b.path, b.type_id);
                        }
                    }
                }
            }}
        }
    }
    println!("total m_Local* bindings: {}", found);

    // Reconstruct bone paths from a SkinnedMeshRenderer and CRC them
    for (f,e) in bundle.iter_objects() {
        if e.class_id==ids::SKINNED_MESH_RENDERER {
            if let Some(o)=resolver.find(f,e.path_id){ if let Ok(r)=o.typed::<unity_asset_model::classes::renderer::Renderer>() {
                println!("SMR bones={}", r.bones.len());
                for (i,bp) in r.bones.iter().enumerate().take(6) {
                    // walk transform up
                    let mut parts=Vec::new();
                    let mut cur=resolver.resolve_opt(f,*bp).and_then(|t|t.typed::<Transform>().ok());
                    let mut guard=0;
                    while let Some(t)=cur {
                        guard+=1; if guard>200{break;}
                        let go=resolver.resolve_opt(f,t.game_object).and_then(|g|g.typed::<GameObject>().ok());
                        if let Some(g)=go { parts.push(g.name); }
                        cur = if t.father.is_null(){None}else{ resolver.resolve_opt(f,t.father).and_then(|x|x.typed::<Transform>().ok()) };
                    }
                    parts.reverse();
                    let full=parts.join("/");
                    println!("  bone[{i}] path={} crc(full)={:08x} crc(last)={:08x}", full, crc32(&full), crc32(parts.last().unwrap_or(&String::new())));
                }
                break;
            }}
        }
    }
    Ok(())
}
