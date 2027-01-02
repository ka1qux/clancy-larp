//! The forms of a program for an RX 7000, with the clean-up stage and without it, as files to compare: `forms <the game's folder> <folder> <hash>…`
use clancy_native_pack::{Card, hash, of_game, program, set_card};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [game, out, hashes @ ..] = &args[..] else { panic!("forms <the game's folder> <folder> <hash>...") };
    let wanted: Vec<u64> = hashes.iter().map(|h| u64::from_str_radix(h, 16).expect("a hash")).collect();
    let card = Card { nvidia: false, amd: true, rdna2: false, rdna3: true, navi33: false, lanes: 64, rays: true, barycentrics: true };
    set_card(card);
    std::fs::create_dir_all(out).expect("the folder");
    for (h, container) in of_game(game.as_ref(), 8).expect("the game's files") {
        debug_assert_eq!(h, hash(&container));
        if !wanted.contains(&h) {
            continue;
        }
        for (form, made) in [("curto", program(h, &container, false)), ("longo", clancy_native_shader::emit::without_lean(|| program(h, &container, false)))] {
            for (k, one) in made.into_iter().enumerate() {
                match one {
                    Ok(m) => std::fs::write(format!("{out}/{h:016x}-{k}-{form}.dxil"), m.code).expect("a file"),
                    Err(_) => println!("{h:016x} {k} {form}: not made"),
                }
            }
        }
        println!("{h:016x}");
    }
}
