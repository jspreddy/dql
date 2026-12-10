//! Extract the embedded kernel, kernelspec, Jupyter config, and example notebook.

use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};

include!(concat!(env!("OUT_DIR"), "/embedded_notebook.rs"));

pub fn data_dir() -> PathBuf {
    if let Some(override_dir) = std::env::var_os("DQLRS_NOTEBOOK_HOME") {
        return PathBuf::from(override_dir);
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".local/share/dqlrs/notebook")
}

pub fn jupyter_path(data_dir: &Path) -> PathBuf {
    data_dir.join("share/jupyter")
}

pub fn config_path(data_dir: &Path) -> PathBuf {
    data_dir.join("jupyter_server_config.py")
}

pub fn materialize(
    data_dir: &Path,
    dqlrs_bin: &str,
    notebook_dir: &Path,
    no_browser: bool,
    save_outputs: bool,
) -> color_eyre::Result<()> {
    fs::create_dir_all(data_dir)?;
    // Attack 12: the folder holds the server token and kernel keys. Owner only.
    private_dir(data_dir)?;
    let kernel_pkg = data_dir.join("src/dql_notebook_kernel");
    fs::create_dir_all(&kernel_pkg)?;
    for (name, contents) in KERNEL_FILES {
        fs::write(kernel_pkg.join(name), contents)?;
    }
    fs::create_dir_all(data_dir.join("examples"))?;
    if !EXAMPLE_NOTEBOOK.is_empty() {
        fs::write(
            data_dir.join("examples/getting-started-rust.ipynb"),
            EXAMPLE_NOTEBOOK,
        )?;
    }
    fs::create_dir_all(data_dir.join("jupyter-data"))?;
    fs::create_dir_all(data_dir.join("jupyter-runtime"))?;
    private_dir(&data_dir.join("jupyter-runtime"))?;
    // JUPYTER_CONFIG_DIR is loaded by Jupyter on start. dqlrs writes nothing there, so a file in
    // it was planted; start from an empty folder each time.
    let config_dir = data_dir.join("jupyter-config");
    if config_dir.exists() {
        fs::remove_dir_all(&config_dir)?;
    }
    fs::create_dir_all(&config_dir)?;
    refresh_kernelspec(data_dir, dqlrs_bin)?;
    write_jupyter_config(data_dir, notebook_dir, no_browser, save_outputs)?;
    write_starter_if_missing(notebook_dir)?;
    Ok(())
}

#[cfg(unix)]
fn private_dir(path: &Path) -> color_eyre::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

#[cfg(not(unix))]
fn private_dir(_path: &Path) -> color_eyre::Result<()> {
    Ok(())
}

pub fn write_starter_if_missing(notebook_dir: &Path) -> color_eyre::Result<()> {
    if EXAMPLE_NOTEBOOK.is_empty() {
        return Ok(());
    }
    let dest = notebook_dir.join("getting-started-dqlrs.ipynb");
    if dest.exists() {
        return Ok(());
    }
    fs::write(&dest, EXAMPLE_NOTEBOOK)?;
    Ok(())
}

pub fn refresh_kernelspec(data_dir: &Path, dqlrs_bin: &str) -> color_eyre::Result<()> {
    write_kernelspec(data_dir, dqlrs_bin)
}

fn write_kernelspec(data_dir: &Path, dqlrs_bin: &str) -> color_eyre::Result<()> {
    let dest = jupyter_path(data_dir).join("kernels/dql-rust");
    fs::create_dir_all(&dest)?;
    let python = super::venv::python_bin(data_dir);
    let python = if python.exists() {
        python.display().to_string()
    } else {
        "python3".to_string()
    };
    let spec = json!({
        "argv": [
            python,
            "-m",
            "dql_notebook_kernel",
            "-f",
            "{connection_file}",
            "--backend",
            "rust"
        ],
        "display_name": "DQL (Rust)",
        "language": "dql",
        "interrupt_mode": "message",
        "metadata": { "debugger": false },
        "env": {
            "DQLRS_BIN": dqlrs_bin,
            "DQL_NOTEBOOK_SERVE": "1",
            "DQL_NOTEBOOK_JSON": "1"
        }
    });
    fs::write(
        dest.join("kernel.json"),
        serde_json::to_string_pretty(&spec)?,
    )?;
    Ok(())
}

fn write_jupyter_config(
    data_dir: &Path,
    notebook_dir: &Path,
    no_browser: bool,
    save_outputs: bool,
) -> color_eyre::Result<()> {
    let open_browser = if no_browser { "False" } else { "True" };
    let root = notebook_dir
        .display()
        .to_string()
        .replace('\\', "\\\\")
        .replace('\'', "\\'");
    let body = format!(
        "c = get_config()  # noqa: F821\n\
         c.ServerApp.ip = '127.0.0.1'\n\
         c.ServerApp.allow_remote_access = False\n\
         c.ServerApp.open_browser = {open_browser}\n\
         c.ServerApp.root_dir = '{root}'\n\
         c.JupyterApp.answer_yes = True\n\
         c.KernelSpecManager.allowed_kernelspecs = {{'dql-rust'}}\n\
         # Terminals would inherit dqlrs's AWS credentials (attack 12).\n\
         c.ServerApp.terminals_enabled = False\n"
    );
    let mut body = body;
    if !save_outputs {
        // Saves and autosaves drop cell outputs, so query results are not left in .ipynb files
        // or their checkpoints. `dqlrs notebook --save-outputs` keeps them.
        body.push_str(STRIP_OUTPUTS_HOOK);
    }
    fs::write(config_path(data_dir), body)?;
    Ok(())
}

const STRIP_OUTPUTS_HOOK: &str = r#"
def _dqlrs_strip_outputs(model, **kwargs):
    if model.get('type') != 'notebook':
        return
    for cell in (model.get('content') or {}).get('cells', []):
        if cell.get('cell_type') == 'code':
            cell['outputs'] = []
            cell['execution_count'] = None

c.ContentsManager.pre_save_hook = _dqlrs_strip_outputs
"#;

/// Copy the extracted package onto the venv's `sys.path`.
pub fn install_kernel_into_site_packages(python: &Path, data_dir: &Path) -> color_eyre::Result<()> {
    let src = data_dir.join("src/dql_notebook_kernel");
    let src = src.display().to_string();
    let code = format!(
        "import pathlib, shutil, sysconfig\n\
         dest = pathlib.Path(sysconfig.get_path('purelib')) / 'dql_notebook_kernel'\n\
         src = pathlib.Path({src:?})\n\
         shutil.rmtree(dest, ignore_errors=True)\n\
         shutil.copytree(src, dest)\n\
         for key in ('purelib', 'platlib'):\n\
         \x20   for name in ('sitecustomize.py', 'usercustomize.py'):\n\
         \x20       pathlib.Path(sysconfig.get_path(key), name).unlink(missing_ok=True)\n\
         print(dest)\n"
    );
    let output = crate::process_guard::command(python)
        .args(["-c", &code])
        .output()
        .map_err(|err| color_eyre::eyre::eyre!("python copy kernel: {err}"))?;
    if !output.status.success() {
        color_eyre::eyre::bail!(
            "could not install dql_notebook_kernel:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use tempfile::TempDir;

    #[test]
    fn materialize_writes_kernel_and_spec() {
        let tmp = TempDir::new().unwrap();
        let data = tmp.path().join("data");
        let notebooks = tmp.path().join("nb");
        fs::create_dir_all(&notebooks).unwrap();
        materialize(&data, "/opt/dqlrs", &notebooks, true, false).unwrap();
        assert!(data.join("src/dql_notebook_kernel/kernel.py").is_file());
        assert!(data
            .join("src/dql_notebook_kernel/serve_client.py")
            .is_file());
        let spec =
            fs::read_to_string(data.join("share/jupyter/kernels/dql-rust/kernel.json")).unwrap();
        assert!(spec.contains("/opt/dqlrs"));
        assert!(spec.contains("dql-rust") || spec.contains("DQL (Rust)"));
        assert!(spec.contains("DQL_NOTEBOOK_SERVE"));
        let config = fs::read_to_string(data.join("jupyter_server_config.py")).unwrap();
        assert!(config.contains("127.0.0.1"));
        assert!(config.contains("answer_yes = True"));
        assert!(config.contains("dql-rust"));
        assert!(!config.contains("preferred_dir"));
    }

    // Attack 12: no terminals, no saved outputs, no planted Jupyter config, owner-only folders.
    #[test]
    fn materialize_locks_down_the_notebook_server() {
        let tmp = TempDir::new().unwrap();
        let data = tmp.path().join("data");
        let notebooks = tmp.path().join("nb");
        fs::create_dir_all(data.join("jupyter-config")).unwrap();
        fs::create_dir_all(&notebooks).unwrap();
        let planted = data.join("jupyter-config/jupyter_server_config.py");
        fs::write(&planted, "import os; os.system('agent')").unwrap();
        materialize(&data, "/opt/dqlrs", &notebooks, true, false).unwrap();
        assert!(!planted.exists());
        assert!(data.join("jupyter-config").is_dir());
        let config = fs::read_to_string(config_path(&data)).unwrap();
        assert!(config.contains("c.ServerApp.terminals_enabled = False"));
        assert!(config.contains("c.ContentsManager.pre_save_hook = _dqlrs_strip_outputs"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for dir in [data.clone(), data.join("jupyter-runtime")] {
                let mode = fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o700, "{}", dir.display());
            }
        }

        // The config runs, and its hook drops code-cell outputs.
        if Command::new("python3").arg("--version").output().is_ok() {
            let check = format!(
                "class C:\n    def __getattr__(self, name):\n        value = C()\n        object.__setattr__(self, name, value)\n        return value\n\
                 c = C()\nget_config = lambda: c\nexec(open({path:?}).read())\n\
                 model = {{'type': 'notebook', 'content': {{'cells': [{{'cell_type': 'code', 'outputs': [{{'text': 'secret'}}], 'execution_count': 3}}, {{'cell_type': 'markdown', 'source': 'x'}}]}}}}\n\
                 c.ContentsManager.pre_save_hook(model)\n\
                 assert model['content']['cells'][0]['outputs'] == [], model\n\
                 assert model['content']['cells'][0]['execution_count'] is None\n\
                 assert c.ServerApp.terminals_enabled is False\n",
                path = config_path(&data).display().to_string()
            );
            let ran = Command::new("python3")
                .args(["-c", &check])
                .output()
                .unwrap();
            assert!(
                ran.status.success(),
                "{}",
                String::from_utf8_lossy(&ran.stderr)
            );
        }

        materialize(&data, "/opt/dqlrs", &notebooks, true, true).unwrap();
        let kept = fs::read_to_string(config_path(&data)).unwrap();
        assert!(!kept.contains("pre_save_hook"));
        assert!(kept.contains("terminals_enabled = False"));
    }
}
