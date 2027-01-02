//! The raw forms of the programs behind the reflections and the shadows, for a start that finds them missing.
//!
//! Only who wants raw reflections or shadows has them: `clancy-native.exe`, which lies beside this program and made the other pack, makes them in some
//! seconds (`native-raw`). Whoever else started this program can leave word of another maker.
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The maker, the game's program and what the forms are made for, with `|` between them.
const BY: &str = "CLANCY_NATIVE_RAW_BY";
/// It takes some seconds. The game does not wait for ever for something it can do without.
const PATIENCE: Duration = Duration::from_secs(90);

/// Has `pack` made if the player wants raw reflections or shadows and it isn't there, or is not `whole`: one of an earlier version has not the shadows.
pub(in crate::render) fn if_wanted(pack: &Path, whole: impl Fn() -> bool) {
    if !(super::raw_wanted() || super::shadows::wants()) || pack.is_file() && whole() {
        return;
    }
    let Some(by) = std::env::var(BY).ok().filter(|by| !by.is_empty()).or_else(|| beside(pack.parent()?, std::env::var_os("CLANCY_GAME_DIR").map(PathBuf::from))) else {
        tracing::warn!("Ray Reconstruction: no raw forms of the programs behind the reflections and the shadows: clancy-native.exe, which makes them, is not in the folder");
        return;
    };
    let since = Instant::now();
    match ask(&by, pack, PATIENCE) {
        Ok(()) => tracing::info!("Ray Reconstruction: the raw forms of the programs behind the reflections and the shadows were made now, in {:.1} s", since.elapsed().as_secs_f32()),
        Err(why) => tracing::warn!("Ray Reconstruction: no raw forms of the programs behind the reflections and the shadows: {why}"),
    }
}

/// The maker in the folder of the packs, for the game in the folder named, else in that one.
fn beside(folder: &Path, game: Option<PathBuf>) -> Option<String> {
    let maker = folder.join("clancy-native.exe");
    let game = game.filter(|g| !g.as_os_str().is_empty()).unwrap_or_else(|| folder.to_owned()).join(crate::title::PROGRAM);
    maker.is_file().then(|| Some([maker.to_str()?, game.to_str()?, ""].join("|")))?
}

fn ask(by: &str, pack: &Path, patience: Duration) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut by = by.splitn(3, '|');
    let (Some(maker), Some(game), Some(build)) = (by.next(), by.next(), by.next()) else { return Err("it is not known who makes them".into()) };
    let folder = pack.parent().ok_or("they have no folder")?;
    let mut other = Command::new(maker);
    other.arg("native-raw").arg(game).arg(folder).arg(build).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW);
    let mut other = other.spawn().map_err(|e| format!("starting {maker}: {e}"))?;
    let since = Instant::now();
    let ended = loop {
        match other.try_wait().map_err(|e| e.to_string())? {
            Some(ended) => break ended,
            None if since.elapsed() >= patience => {
                let _ = other.kill();
                let _ = other.wait();
                return Err(format!("they were not made within {} s", patience.as_secs()));
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    if ended.success() && pack.is_file() { Ok(()) } else { Err(format!("they were not made ({ended})")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_maker_lies_beside_the_packs() {
        let at = std::env::temp_dir().join(format!("clancy raw maker {}", std::process::id()));
        std::fs::create_dir_all(&at).unwrap();
        assert_eq!(beside(&at, None), None);
        std::fs::write(at.join("clancy-native.exe"), b"").unwrap();
        let here = at.display();
        assert_eq!(beside(&at, Some(r"D:\game".into())).unwrap(), format!(r"{here}\clancy-native.exe|D:\game\{}|", crate::title::PROGRAM));
        assert_eq!(beside(&at, None).unwrap(), format!(r"{here}\clancy-native.exe|{here}\{}|", crate::title::PROGRAM));
        let _ = std::fs::remove_dir_all(&at);
    }

    #[test]
    fn whoever_is_named_makes_them() {
        let at = std::env::temp_dir().join(format!("clancy raw made {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&at);
        std::fs::create_dir_all(&at).unwrap();
        let pack = at.join("render.raw.pack");
        let maker = |name: &str, text: &str| {
            let file = at.join(name);
            std::fs::write(&file, text).unwrap();
            format!("{}|D:\\the game\\game.exe|0f nvidia-32", file.display())
        };
        let long = Duration::from_secs(60);
        assert!(ask("nobody", &pack, long).is_err() && ask(r"C:\there is no such program.exe|a|b", &pack, long).is_err());
        assert!(ask(&maker("fails.cmd", "@exit /b 1\r\n"), &pack, long).unwrap_err().contains("not made"));
        assert!(ask(&maker("lies.cmd", "@exit /b 0\r\n"), &pack, long).is_err(), "nothing is there");
        assert!(ask(&maker("slow.cmd", "@ping -n 20 127.0.0.1 >nul\r\n"), &pack, Duration::from_millis(300)).unwrap_err().contains("within"));
        // (It writes down what it was given, in the folder it was given.)
        ask(&maker("makes.cmd", "@echo %1 %2 %4> \"%~3\\render.raw.pack\"\r\n@exit /b 0\r\n"), &pack, long).unwrap();
        let said = std::fs::read_to_string(&pack).unwrap();
        assert!(said.contains("native-raw") && said.contains(r"D:\the game\game.exe") && said.contains("0f nvidia-32"), "{said}");
        let _ = std::fs::remove_dir_all(&at);
    }
}
