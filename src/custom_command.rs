use std::{
    env, io,
    path::PathBuf,
    process::{Command, Stdio},
};

pub struct Template {
    program: String,
    args: Vec<String>,
    pub parameter: Option<String>,
}

impl Template {
    pub fn parse(value: &str) -> Result<Self, &'static str> {
        if value.contains(['\0', '\r', '\n']) {
            return Err("Enter one command line.");
        }
        let words = shlex::split(value).ok_or("Close the quotes in the command.")?;
        let mut words = words.into_iter();
        let program = words
            .next()
            .filter(|word| !word.is_empty())
            .ok_or("Enter a command.")?;
        if program.contains(['{', '}']) {
            return Err("Put the parameter in an argument after the executable.");
        }
        let args: Vec<_> = words.collect();
        let mut parameter = None;
        for arg in &args {
            let mut remaining = arg.as_str();
            while let Some(start) = remaining.find('{') {
                let (before, tail) = remaining.split_at(start);
                let (name, rest) = tail[1..]
                    .split_once('}')
                    .ok_or("Close the parameter with }.")?;
                if before.contains('}')
                    || name.is_empty()
                    || !name
                        .chars()
                        .all(|char| char.is_ascii_alphanumeric() || char == '_')
                {
                    return Err("Use a parameter name like {path}.");
                }
                if parameter
                    .as_deref()
                    .is_some_and(|previous| previous != name)
                {
                    return Err("Use one parameter name per command.");
                }
                parameter = Some(name.to_owned());
                remaining = rest;
            }
            if remaining.contains('}') {
                return Err("Use a parameter name like {path}.");
            }
        }
        Ok(Self {
            program,
            args,
            parameter,
        })
    }

    pub fn path_completion(&self) -> Option<crate::command_paths::PathCompletion> {
        if self.parameter.as_deref() != Some("path") {
            return None;
        }
        let (prefix, _) = self.args.iter().find_map(|arg| arg.split_once("{path}"))?;
        crate::command_paths::for_template(prefix)
    }

    pub fn resolve(&self, value: &str) -> Invocation {
        let value = value.trim();
        let placeholder = self.parameter.as_ref().map(|name| format!("{{{name}}}"));
        let args = self
            .args
            .iter()
            .filter_map(|arg| {
                if let Some(placeholder) = &placeholder
                    && arg.contains(placeholder)
                {
                    if value.is_empty() {
                        return None;
                    }
                    return Some(expand_home(&arg.replace(placeholder, value)));
                }
                Some(expand_home(arg))
            })
            .collect();
        Invocation {
            program: expand_home(&self.program),
            args,
        }
    }
}

pub struct Invocation {
    program: String,
    args: Vec<String>,
}

impl Invocation {
    pub fn display(&self) -> String {
        shlex::try_join(
            std::iter::once(self.program.as_str()).chain(self.args.iter().map(String::as_str)),
        )
        .unwrap_or_else(|_| self.program.clone())
    }

    pub fn run(&self) -> io::Result<()> {
        let mut paths: Vec<PathBuf> = env::var_os("PATH")
            .iter()
            .flat_map(env::split_paths)
            .filter(|path| path.is_absolute())
            .collect();
        paths.extend(
            [
                "/opt/homebrew/bin",
                "/usr/local/bin",
                "/usr/bin",
                "/bin",
                "/usr/sbin",
                "/sbin",
            ]
            .map(PathBuf::from),
        );
        if let Some(home) = env::var_os("HOME") {
            paths.push(PathBuf::from(home).join(".local/bin"));
        }
        let path = env::join_paths(paths).map_err(io::Error::other)?;
        // Interpolated values remain argument text in the spawned process.
        let status = Command::new(&self.program)
            .args(&self.args)
            .env("PATH", path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|error| {
                if error.kind() == io::ErrorKind::NotFound {
                    io::Error::new(
                        error.kind(),
                        format!("Command not found: {}. Check its path.", self.program),
                    )
                } else {
                    error
                }
            })?;
        if status.success() {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "{} exited with {status}.",
                self.program
            )))
        }
    }
}

fn expand_home(value: &str) -> String {
    if let Some(path) = value.strip_prefix("~/")
        && let Some(home) = env::var_os("HOME")
    {
        return PathBuf::from(home)
            .join(path)
            .to_string_lossy()
            .into_owned();
    }
    value.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_optional_argument_without_splitting_parameter_text() {
        let template = Template::parse(r#"code --new-window '/Work/{path}'"#).unwrap();
        assert_eq!(template.parameter.as_deref(), Some("path"));
        assert_eq!(template.resolve("").args, ["--new-window"]);
        assert_eq!(
            template.resolve("A B; echo x").args,
            ["--new-window", "/Work/A B; echo x"]
        );
        assert!(Template::parse("{program} {path}").is_err());
        assert!(Template::parse("code {first} {second}").is_err());
    }

    #[test]
    fn runs_an_executable_with_the_parameter_as_one_argument() {
        Template::parse("/bin/test {path} = 'folder name; example'")
            .unwrap()
            .resolve("folder name; example")
            .run()
            .unwrap();
    }
}
