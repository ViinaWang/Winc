//! 以临时副本与只能读写文件的格式化工具交换内容。

use std::hash::{BuildHasher, RandomState};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use super::{MAX_OUTPUT, ToolPlace};

/// 每次运行独占一个临时目录，保留源文件扩展名，工具退出后删除目录及其内容。
pub(super) struct FormatFile {
    dir: PathBuf,
    path: PathBuf,
}

impl FormatFile {
    /// 本机使用系统临时目录，SSH 使用工具所在文件系统中的目录。
    pub(super) fn new(file: &Path, input: &[u8]) -> io::Result<Self> {
        let parent = match ToolPlace::of(file) {
            ToolPlace::Local => std::env::temp_dir(),
            ToolPlace::Remote(_) => file
                .parent()
                .and_then(|dir| dir.ancestors().find(|dir| winc_backend::fs::is_dir(dir)))
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?
                .to_path_buf(),
            ToolPlace::Wsl(_) => return Err(io::Error::from(io::ErrorKind::Unsupported)),
        };
        let random = RandomState::new();
        for attempt in 0..8u32 {
            let suffix = random.hash_one((std::process::id(), attempt));
            let dir = winc_backend::join(&parent, &format!(".winc-format-{suffix:016x}"));
            match create_dir(&dir) {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
                Ok(()) => {}
            }
            let mut path = dir.join("buffer");
            if let Some(extension) = file.extension() {
                path.set_extension(extension);
            }
            let copy = Self { dir, path };
            // 在写入文档之前限制 Unix 和 SSH 目录的权限。
            winc_backend::fs::set_mode(&copy.dir, 0o700)?;
            winc_backend::fs::create_new(&copy.path, input)?;
            return Ok(copy);
        }
        Err(io::Error::from(io::ErrorKind::AlreadyExists))
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    /// 与管道输出使用相同的长度上限。
    pub(super) fn read(&self) -> io::Result<Vec<u8>> {
        let mut file = winc_backend::fs::open(&self.path, 0)?;
        let mut output = Vec::new();
        file.reader()?
            .take(MAX_OUTPUT as u64 + 1)
            .read_to_end(&mut output)?;
        Ok(output)
    }
}

impl Drop for FormatFile {
    fn drop(&mut self) {
        let _ = winc_backend::fs::remove_all(&self.dir);
    }
}

/// 新建本机目录时在 Unix 上直接使用 0700；远端目录随后由调用方限制权限。
fn create_dir(dir: &Path) -> io::Result<()> {
    if winc_backend::is_remote(dir) {
        return winc_backend::fs::create_dir(dir);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(dir)
    }
    #[cfg(not(unix))]
    winc_backend::fs::create_dir(dir)
}

/// 返回工具所在系统中的路径。
pub(super) fn native_path(file: &Path) -> PathBuf {
    if let Some(place) = crate::wsl::locate_here(file) {
        PathBuf::from(place.path)
    } else if winc_backend::is_remote(file) {
        PathBuf::from(winc_backend::native_lossy(file).into_owned())
    } else {
        file.to_owned()
    }
}
