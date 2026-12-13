use log::info;
use rand::TryRngCore;
use rand::rngs::OsRng;
use std::fs::OpenOptions;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// この中のファイルは、単独でもフォルダごとでも削除の対象にしない。
#[cfg(not(windows))]
fn system_dirs() -> Vec<PathBuf> {
    [
        "/bin", "/boot", "/dev", "/etc", "/lib", "/lib64", "/proc", "/sbin", "/sys", "/usr",
        "/System", "/Library", "/Applications",
    ]
    .iter()
    .map(PathBuf::from)
    .collect()
}

#[cfg(windows)]
fn system_dirs() -> Vec<PathBuf> {
    ["SystemRoot", "ProgramFiles", "ProgramFiles(x86)", "ProgramData"]
        .iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .collect()
}

/// 中のフォルダは指定できるが、それ自体を丸ごと指定することは許可しない場所。
fn top_level_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = dirs::home_dir().into_iter().collect();
    #[cfg(not(windows))]
    dirs.extend(["/home", "/Users", "/opt", "/root", "/run", "/var", "/mnt", "/media", "/Volumes"].map(PathBuf::from));
    dirs
}

/// リンクや `..` を解決した実際の場所にそろえる。存在しない場所は比べる必要がないので除く。
fn resolve(dirs: Vec<PathBuf>) -> Vec<PathBuf> {
    dirs.into_iter()
        .filter_map(|dir| dir.canonicalize().ok())
        .collect()
}

fn is_in_system_dir(resolved: &Path) -> bool {
    resolve(system_dirs())
        .iter()
        .any(|dir| resolved.starts_with(dir))
}

/// 別のドライブや USB メモリなどを取り付けた場所そのものか。Windows では `D:\` がルートとして断られるので、
/// それにそろえる。
#[cfg(unix)]
fn is_mount_root(resolved: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;

    let device = |path: &Path| std::fs::metadata(path).map(|metadata| metadata.dev()).ok();
    resolved.parent().is_some_and(|parent| device(parent) != device(resolved))
}

#[cfg(not(unix))]
fn is_mount_root(_resolved: &Path) -> bool {
    false
}

/// 入力された1行を、対象のファイルの一覧にする。フォルダなら中のファイルすべて、ファイルならその1件。
pub fn collect_targets(path: &Path) -> Result<Vec<PathBuf>, String> {
    if path.is_relative() {
        return Err("絶対パスで指定してください。".into());
    }

    let metadata = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if metadata.file_type().is_symlink() {
        return Err("リンクは指定できません。実際の場所を指定してください。".into());
    }
    if metadata.is_file() {
        check_file(path)?;
        return Ok(vec![path.to_path_buf()]);
    }

    let resolved = path.canonicalize().map_err(|e| e.to_string())?;
    if resolved.parent().is_none() || is_mount_root(&resolved) {
        return Err("ドライブやルートの全体は指定できません。".into());
    }
    if is_in_system_dir(&resolved) {
        return Err("システムの場所は指定できません。".into());
    }
    // ホームなどの重要な場所そのものと、それを中に含む場所を断る
    if resolve(top_level_dirs())
        .iter()
        .chain(resolve(system_dirs()).iter())
        .any(|dir| dir.starts_with(&resolved))
    {
        return Err("範囲が広すぎます。中のフォルダを指定してください。".into());
    }

    walk_dir(path).map_err(|e| e.to_string())
}

/// フォルダの中のファイルを集める。リンクはたどらない。
/// たどると、指定していない場所のファイルまで上書きして削除してしまう。
fn walk_dir(dir: &Path) -> Result<Vec<PathBuf>, std::io::Error> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let file_type = entry.file_type()?;

        if file_type.is_dir() {
            files.append(&mut walk_dir(&entry.path())?);
        } else if file_type.is_file() {
            files.push(entry.path());
        }
    }
    Ok(files)
}

/// 上書きの直前にも確かめる。解析のあとでリンクに差し替えられた場合などを断る。
fn check_file(path: &Path) -> Result<(), String> {
    if path.is_relative() {
        return Err("絶対パスではありません。".into());
    }

    let metadata = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !metadata.is_file() {
        return Err("通常のファイルではありません。".into());
    }

    let resolved = path.canonicalize().map_err(|e| e.to_string())?;
    if is_in_system_dir(&resolved) {
        return Err("システムの場所にあるファイルは削除できません。".into());
    }

    Ok(())
}

pub fn overwrite_file(
    overwrite_count: u32,
    file_path: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    // 0回では、上書きしないまま削除してしまう
    if overwrite_count == 0 {
        return Err("上書きの回数は1回以上にしてください。".into());
    }
    check_file(file_path)?;

    let file_size = std::fs::metadata(file_path)?.len();
    let mut rng = OsRng;

    for i in 0..overwrite_count {
        info!("Overwrite iteration: {}", i + 1);
        let mut buffer = vec![0u8; 4096];
        let mut current_position: u64 = 0;

        // 都度ファイルを開き、metadata を更新しながら書き込む
        let mut file = OpenOptions::new().write(true).open(file_path)?;

        while current_position < file_size {
            let bytes_to_write =
                std::cmp::min(buffer.len() as u64, file_size - current_position) as usize;
            // 乱数を得られなければ、削除せずに終える
            rng.try_fill_bytes(&mut buffer[..bytes_to_write])
                .map_err(|e| format!("乱数を生成できませんでした: {e}"))?;
            file.seek(SeekFrom::Start(current_position))?;
            file.write_all(&buffer[..bytes_to_write])?;
            current_position += bytes_to_write as u64;

            // 定期的に sync_all を呼び出す
            if current_position % (1024 * 1024) == 0 {
                // 1MB ごとに sync
                file.sync_all()?;
            }
        }
        file.sync_all()?; // 最後に必ず sync
    }

    // データ領域を乱数で上書きした後、ファイルを削除
    std::fs::remove_file(file_path)?;
    info!("File successfully overwritten and deleted.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// テストごとの作業フォルダ。終わったら消す。
    struct Sandbox(PathBuf);

    impl Sandbox {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("ndelete_rs_{}_{}", std::process::id(), name));
            fs::create_dir_all(&dir).unwrap();
            Sandbox(dir)
        }

        fn file(&self, name: &str, content: &[u8]) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, content).unwrap();
            path
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn deletes_every_file_in_a_folder_and_nothing_else() {
        let sandbox = Sandbox::new("folder");
        let outside = sandbox.file("keep.txt", b"keep");
        let first = sandbox.file("target/a.txt", &vec![7u8; 10_000]);
        let nested = sandbox.file("target/sub/b.txt", b"");

        let mut targets = collect_targets(&sandbox.0.join("target")).unwrap();
        targets.sort();
        assert_eq!(targets, vec![first.clone(), nested.clone()]);

        for target in &targets {
            overwrite_file(3, target).unwrap();
        }
        assert!(!first.exists() && !nested.exists());
        assert!(sandbox.0.join("target/sub").is_dir());
        assert_eq!(fs::read(outside).unwrap(), b"keep");
    }

    #[test]
    fn accepts_a_single_file() {
        let sandbox = Sandbox::new("single");
        let file = sandbox.file("a.txt", b"secret");
        assert_eq!(collect_targets(&file).unwrap(), vec![file.clone()]);
    }

    #[test]
    fn overwrites_the_original_bytes_before_removing_the_file() {
        // 同じ中身を指すハードリンクを残し、削除の前に書き換わったことを見る
        let sandbox = Sandbox::new("overwrite");
        let original = vec![42u8; 5_000];
        let file = sandbox.file("a.bin", &original);
        let witness = sandbox.0.join("witness.bin");
        fs::hard_link(&file, &witness).unwrap();

        overwrite_file(1, &file).unwrap();
        let after = fs::read(&witness).unwrap();
        assert_eq!(after.len(), original.len());
        assert_ne!(after, original);
    }

    #[test]
    fn refuses_to_delete_without_overwriting() {
        let sandbox = Sandbox::new("zero");
        let file = sandbox.file("a.txt", b"secret");
        assert!(overwrite_file(0, &file).is_err());
        assert!(file.exists());
    }

    #[test]
    fn refuses_roots_home_and_system_folders() {
        let sandbox = Sandbox::new("dangerous");
        let root = sandbox.0.ancestors().last().unwrap().to_path_buf();
        let home = dirs::home_dir().unwrap();
        for path in [&root, &home, &home.parent().unwrap().to_path_buf()] {
            assert!(collect_targets(path).is_err(), "{path:?} must be refused");
        }
        // `..` を重ねてルートに戻る書き方も断る
        let mut climbing = sandbox.0.clone();
        for _ in sandbox.0.ancestors().skip(1) {
            climbing.push("..");
        }
        assert!(collect_targets(&climbing).is_err(), "{climbing:?} must be refused");

        for dir in system_dirs().iter().filter(|dir| dir.is_dir()) {
            assert!(collect_targets(dir).is_err(), "{dir:?} must be refused");
            if let Some(inside) = fs::read_dir(dir).ok().and_then(|mut entries| entries.next()) {
                assert!(collect_targets(&inside.unwrap().path()).is_err());
            }
        }
    }

    #[test]
    fn refuses_relative_missing_and_empty_paths() {
        assert!(collect_targets(Path::new("target")).is_err());
        assert!(collect_targets(Path::new("")).is_err());
        assert!(collect_targets(&std::env::temp_dir().join("ndelete_rs_missing")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn never_follows_links_out_of_the_folder() {
        use std::os::unix::fs::symlink;

        let sandbox = Sandbox::new("links");
        let outside = sandbox.file("outside/keep.txt", b"keep");
        let inside = sandbox.file("target/a.txt", b"a");
        symlink(&outside, sandbox.0.join("target/file-link")).unwrap();
        symlink(sandbox.0.join("outside"), sandbox.0.join("target/dir-link")).unwrap();

        assert_eq!(collect_targets(&sandbox.0.join("target")).unwrap(), vec![inside]);
        assert!(collect_targets(&sandbox.0.join("target/dir-link")).is_err());
        assert!(overwrite_file(1, &sandbox.0.join("target/file-link")).is_err());
        assert_eq!(fs::read(outside).unwrap(), b"keep");
    }
}
