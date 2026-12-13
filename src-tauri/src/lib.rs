use std::{collections::HashMap, path::PathBuf, result::Result};

use log::info;
use serde_json::{Value, json};

mod delete;

// Learn more about Tauri commands at https://tauri.app/develop/calling-rust/
#[tauri::command]
fn function_analytics(n: u32, paths: &str) -> Result<Value, String> {
    info!("delete count: {}, paths: {:?}", n, paths);
    if n == 0 {
        return Err("上書きの回数は1回以上にしてください。".into());
    }
    let to_filepaths = targets_from_input(paths)?;

    info!("delete count: {}, paths: {:?}", n, to_filepaths);
    Ok(json!({
        "message": "success",
        "delete_count": n,
        "paths": to_filepaths,
    }))
}

/// 改行区切りの入力を、重複のないファイルの一覧にする。1行でも指定できない場所があれば、全体を断る。
fn targets_from_input(paths: &str) -> Result<Vec<PathBuf>, String> {
    let mut targets = vec![];
    for line in paths.lines() {
        // start, endの""を削除
        let line = line.trim().trim_matches('"');
        if line.is_empty() {
            continue;
        }

        let found = delete::ndelete::collect_targets(&PathBuf::from(line))
            .map_err(|e| format!("{line}: {e}"))?;
        targets.extend(found);
    }
    if targets.is_empty() {
        return Err("対象のファイルがありません。".into());
    }
    // 画面とのやり取りで元の名前に戻せない。ここで断らないと、途中で異常終了する
    if let Some(path) = targets.iter().find(|path| path.to_str().is_none()) {
        return Err(format!("{}: 扱えない文字を含む名前です。", path.display()));
    }

    // 同じファイルを2度処理すると、2度目は必ず失敗として記録される
    targets.sort();
    targets.dedup();
    Ok(targets)
}

#[tauri::command]
async fn function_ndelete(n: u32, paths: Vec<PathBuf>) -> Result<Value, String> {
    info!("delete count: {}, paths: {:?}", n, paths);
    if paths.is_empty() {
        return Err("対象のファイルがありません。".into());
    }
    let mut success_paths = HashMap::new();
    let mut error_paths = HashMap::new();

    for path in paths.iter() {
        match delete::ndelete::overwrite_file(n, path) {
            Ok(_) => {
                success_paths.insert(
                    path,
                    format!("{} deletions have been performed.", n).to_string(),
                );
            }
            Err(e) => {
                error_paths.insert(path, e.to_string());
                continue;
            }
        };

        info!("done: {:?}", path);
    }

    let result = format_result(&success_paths, &error_paths);
    // 記録を保存できなくても、ファイルは削除済み。結果は必ず画面に返す
    let (report_path, report_error) = match save_result_file(&result) {
        Ok(report_path) => (report_path.display().to_string(), None),
        Err(e) => (String::new(), Some(e)),
    };

    Ok(json!({
        "message": format!("done, file has been overwritten and deleted {} times", n),
        "delete_count": n,
        "success_paths": success_paths,
        "error_paths": error_paths,
        "report_path": report_path,
        "report_error": report_error,
    }))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // 開発用のログ設定。配布版にはないので、なくても続ける
    dotenv::from_filename(".env.local").ok();
    env_logger::Builder::from_env(env_logger::Env::default())
        .parse_env("RUST_LOG")
        .init();

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            function_analytics,
            function_ndelete
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

// 成功・失敗結果を人間が理解しやすいように整形し、文字列として返す
fn format_result(
    success_paths: &HashMap<&PathBuf, String>,
    error_paths: &HashMap<&PathBuf, String>,
) -> String {
    let mut result = String::new();

    // 成功結果を整形
    if !success_paths.is_empty() {
        result += "The deletion was completed:\n";
        for (path, message) in success_paths {
            result += &format!("{}: \n{}\n\n", path.display(), message);
        }
    }

    // 失敗結果を整形
    if !error_paths.is_empty() {
        result += "Error:\n";
        for (path, message) in error_paths {
            result += &format!("{}: {}\n", path.display(), message);
        }
    }

    // 本日の日時と
    // プログラム名を記載
    result += &format!(
        "-------------------------\nDeleted program: {}\nDeleted at: {}\n",
        env!("CARGO_PKG_NAME"),
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
    );

    result
}

// クロスプラットフォーム対応
// ドキュメントファイルパスにディレクトリを設けて、ファイルを保存する
fn save_result_file(result: &str) -> Result<PathBuf, String> {
    // ドキュメントファイルパスを取得
    let document_dir = match dirs::document_dir() {
        Some(document_dir) => document_dir,
        None => {
            return Err("Failed to get the document directory path.".into());
        }
    };

    // ドキュメントファイルパスにディレクトリを設ける
    let report_dir = document_dir.join("ndelete_report");
    if !report_dir.exists() {
        std::fs::create_dir_all(&report_dir).map_err(|e| e.to_string())?;
    }

    // ファイル名を生成
    let file_name = format!("report_{}.txt", chrono::Local::now().format("%Y%m%d%H%M%S"));

    // ファイルパスを生成
    let file_path = report_dir.join(file_name);

    // ファイルに書き込む
    match std::fs::write(&file_path, result) {
        Ok(_) => Ok(file_path),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_input_lines_once_each_and_ignores_blank_lines() {
        let dir = std::env::temp_dir().join(format!("ndelete_rs_{}_input", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.txt");
        std::fs::write(&file, b"a").unwrap();

        let input = format!("\n\"{}\"\r\n{}\n\n", dir.display(), file.display());
        assert_eq!(targets_from_input(&input).unwrap(), vec![file]);
        assert!(targets_from_input("\n  \n").is_err());
        // 1行でも断る場所があれば、ほかの行も処理しない
        assert!(targets_from_input(&format!("{}\nrelative", dir.display())).is_err());

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
