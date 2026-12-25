use std::{
    fs::{self, File, OpenOptions},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

#[derive(Debug, Clone)]
pub struct RotatingLog {
    path: PathBuf,
    max_bytes: u64,
    max_files: usize,
    inner: Arc<Mutex<RotatingLogState>>,
}

#[derive(Debug, Default)]
struct RotatingLogState {
    writer: Option<BufWriter<File>>,
    current_bytes: u64,
    dir_ensured: bool,
}

impl RotatingLog {
    pub fn new(path: impl Into<PathBuf>, max_bytes: u64, max_files: usize) -> Self {
        Self {
            path: path.into(),
            max_bytes,
            max_files,
            inner: Arc::new(Mutex::new(RotatingLogState::default())),
        }
    }

    pub fn append_line(&self, line: &str) -> std::io::Result<()> {
        let mut state = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        if !state.dir_ensured {
            if let Some(parent) = self.path.parent() {
                fs::create_dir_all(parent)?;
            }
            state.dir_ensured = true;
        }

        if state.writer.is_none() {
            state.current_bytes = fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
        }

        let line_bytes = line.len() as u64 + 1;
        if state.current_bytes > 0
            && state.current_bytes.saturating_add(line_bytes) > self.max_bytes
        {
            if let Some(mut writer) = state.writer.take() {
                let _ = writer.flush();
            }
            self.rotate()?;
            state.current_bytes = 0;
        }

        if state.writer.is_none() {
            let file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)?;
            state.writer = Some(BufWriter::new(file));
        }

        if let Some(writer) = state.writer.as_mut() {
            if let Err(error) = writeln!(writer, "{line}").and_then(|()| writer.flush()) {
                state.writer = None;
                return Err(error);
            }
            state.current_bytes = state.current_bytes.saturating_add(line_bytes);
        }

        Ok(())
    }

    fn rotate(&self) -> std::io::Result<()> {
        if self.max_files == 0 {
            let _ = fs::remove_file(&self.path);
            return Ok(());
        }

        for index in (1..=self.max_files).rev() {
            let source = rotated_path(&self.path, index);
            let target = rotated_path(&self.path, index + 1);
            if target.exists() {
                let _ = fs::remove_file(&target);
            }
            if source.exists() && index < self.max_files {
                fs::rename(source, target)?;
            }
        }

        let first = rotated_path(&self.path, 1);
        if first.exists() {
            let _ = fs::remove_file(&first);
        }
        if self.path.exists() {
            fs::rename(&self.path, first)?;
        }
        Ok(())
    }
}

fn rotated_path(path: &Path, index: usize) -> PathBuf {
    PathBuf::from(format!("{}.{index}", path.to_string_lossy()))
}
