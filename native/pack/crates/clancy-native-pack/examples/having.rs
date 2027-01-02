//! `having <the game's folder> <offset:word[:length]>...`: which programs have this word at this place (or anywhere with `*`).
use clancy_native_shader::{dxbc::Container, native::native_programs};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let want: Vec<(Option<usize>, u32, Option<usize>)> = a[1..].iter().map(|w| { let p: Vec<&str> = w.split(':').collect();
        (usize::from_str_radix(p[0], 16).ok(), u32::from_str_radix(p[1], 16).unwrap(), p.get(2).map(|l| l.parse().unwrap())) }).collect();
    for (hash, bytes) in clancy_native_pack::of_game(a[0].as_ref(), 8)? {
        let Ok(c) = Container::parse(&bytes) else { continue };
        for (n, p) in c.parts.iter().filter_map(|q| native_programs(q.data).ok()).flatten().enumerate() {
            for (k, w) in want.iter().enumerate() {
                let at = |o: usize| p.code.get(o..o + 4) == Some(&w.1.to_le_bytes()[..]);
                let found = match w.0 { Some(o) => at(o).then_some(o), None => (0..p.code.len() / 4).map(|i| 4 * i).find(|&o| at(o)) };
                if let (Some(o), true) = (found, w.2.is_none_or(|l| l == p.code.len())) { println!("{k} {hash:016x}-{n} {:?} {} at {o:x} key {:016x}", p.stage, p.code.len(), clancy_native_shader::emit::code_key(&p.code)); }
            }
        }
    }
    Ok(())
}
