use crate::instance::UrlScheme;
use std::path::{Path, PathBuf};
use windows::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};

#[derive(Debug, thiserror::Error)]
pub enum SchemeRegistrationError {
    #[error("{operation} for the URL scheme {scheme} failed")]
    Registry {
        scheme: String,
        operation: &'static str,
        #[source]
        source: windows::core::Error,
    },
    #[error("the URL scheme {scheme} opens {command}, not {executable}", executable = executable.display())]
    OtherProgram {
        scheme: String,
        command: String,
        executable: PathBuf,
    },
}

fn class_key(scheme: &UrlScheme) -> String {
    format!(r"Software\Classes\{}", scheme.as_str())
}

fn command_key(scheme: &UrlScheme) -> String {
    format!(r"{}\shell\open\command", class_key(scheme))
}

fn open_command(executable: &Path) -> String {
    format!("\"{}\" \"%1\"", executable.display())
}

fn announce() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

pub fn register_url_scheme(
    scheme: &UrlScheme,
    description: &str,
    executable: &Path,
) -> Result<(), SchemeRegistrationError> {
    let failed = |operation| {
        move |source| SchemeRegistrationError::Registry {
            scheme: scheme.as_str().to_owned(),
            operation,
            source,
        }
    };
    let class = windows_registry::CURRENT_USER
        .create(class_key(scheme))
        .map_err(failed("creating the class key"))?;
    class
        .set_string("", format!("URL:{description}"))
        .map_err(failed("naming the class"))?;
    class
        .set_string("URL Protocol", "")
        .map_err(failed("marking the class as a protocol"))?;
    windows_registry::CURRENT_USER
        .create(command_key(scheme))
        .and_then(|command| command.set_string("", open_command(executable)))
        .map_err(failed("setting the open command"))?;
    announce();
    Ok(())
}

pub fn unregister_url_scheme(
    scheme: &UrlScheme,
    executable: &Path,
) -> Result<(), SchemeRegistrationError> {
    let failed = |operation| {
        move |source| SchemeRegistrationError::Registry {
            scheme: scheme.as_str().to_owned(),
            operation,
            source,
        }
    };
    let command = windows_registry::CURRENT_USER
        .open(command_key(scheme))
        .and_then(|command| command.get_string(""))
        .map_err(failed("reading the open command"))?;
    match command == open_command(executable) {
        true => {
            windows_registry::CURRENT_USER
                .remove_tree(class_key(scheme))
                .map_err(failed("removing the class key"))?;
            announce();
            Ok(())
        }
        false => Err(SchemeRegistrationError::OtherProgram {
            scheme: scheme.as_str().to_owned(),
            command,
            executable: executable.to_owned(),
        }),
    }
}
