use std::fmt;
use std::path::{Path, PathBuf};

use crate::factory::Factory;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Computer<'a> {
    Home,
    Worker(&'a str),
}

pub(crate) use super::HOME;

impl<'a> Computer<'a> {
    pub(crate) fn qualifier(self) -> &'a str {
        match self {
            Self::Home => HOME,
            Self::Worker(id) => id,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NamedPath<'a> {
    Unqualified(&'a str),
    Qualified { computer: Computer<'a>, path: &'a str },
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NameError {
    Empty,
    Relative,
    #[cfg(not(windows))]
    DrivePath,
    InvalidComputer(String),
    ReservedComputer,
    UnknownComputer(String),
    Unmatched,
    Ambiguous(Vec<String>),
}

impl fmt::Display for NameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("Give the path to the file."),
            Self::Relative => f.write_str("Give an absolute path after the computer's name, as <computer>:<path>."),
            #[cfg(not(windows))]
            Self::DrivePath => {
                f.write_str("A Windows drive path can't be used here. Use an absolute path on the computer that holds the file.")
            }
            Self::InvalidComputer(id) => write!(f, "{id:?} isn’t a computer id. Use <computer>:<path> with the exact id, or home:<path>."),
            Self::ReservedComputer => {
                f.write_str("The computer id home is reserved for this Claktory. Rename the other computer’s id before using named paths.")
            }
            Self::UnknownComputer(id) => {
                write!(f, "There's no computer with the id {id:?}. Use <computer>:<path>, or home:<path> for Claktory's own computer.")
            }
            Self::Unmatched => f.write_str(
                "That path doesn't match a known computer's folders. Use <computer>:<path>, or home:<path> for Claktory's own computer.",
            ),
            Self::Ambiguous(ids) => write!(
                f,
                "That path matches folders on more than one computer ({}). Use <computer>:<path> to say which one.",
                ids.join(", ")
            ),
        }
    }
}

pub(crate) fn parse(text: &str) -> Result<NamedPath<'_>, NameError> {
    if text.trim().is_empty() {
        return Err(NameError::Empty);
    }
    if let Some((prefix, path)) = text.split_once(':').filter(|(prefix, _)| !prefix.contains(['/', '\\']) && !drive_path(text)) {
        if !valid_id(prefix) {
            let shown = prefix.chars().filter(|c| !c.is_control() && !super::shown_badly(*c)).take(40).collect();
            return Err(NameError::InvalidComputer(shown));
        }
        let computer = if prefix == HOME { Computer::Home } else { Computer::Worker(prefix) };
        if path.trim().is_empty() {
            return Err(NameError::Empty);
        }
        return Ok(NamedPath::Qualified { computer, path });
    }
    Ok(NamedPath::Unqualified(text))
}

fn drive_path(text: &str) -> bool {
    matches!(text.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic())
}

pub(crate) fn valid_id(id: &str) -> bool {
    matches!(id.len(), 2..=64)
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && id.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Location<'a> {
    pub computer: Computer<'a>,
    pub path: PathBuf,
}

pub(crate) struct WorkerRoot<'a> {
    pub id: &'a str,
    pub path: &'a Path,
}

pub(crate) fn resolve<'a>(
    name: NamedPath<'a>,
    executing: Computer<'a>,
    cwd: &Path,
    home_roots: &[PathBuf],
    workers: &[WorkerRoot<'a>],
) -> Result<Location<'a>, NameError> {
    let path = match name {
        NamedPath::Qualified { computer, path } => {
            if computer == Computer::Worker(HOME) {
                return Err(NameError::ReservedComputer);
            }
            if let Computer::Worker(id) = computer
                && !workers.iter().any(|root| root.id == id)
            {
                return Err(NameError::UnknownComputer(id.to_owned()));
            }
            if !Path::new(path).is_absolute() {
                return Err(NameError::Relative);
            }
            return Ok(Location { computer, path: factory_agent::tools::fs::resolve(cwd, path) });
        }
        NamedPath::Unqualified(path) => path,
    };
    #[cfg(not(windows))]
    if drive_path(path) {
        return Err(NameError::DrivePath);
    }
    let absolute = factory_agent::tools::fs::resolve(cwd, path);
    if !Path::new(path).is_absolute() {
        return match executing {
            Computer::Worker(HOME) => Err(NameError::ReservedComputer),
            computer => Ok(Location { computer, path: absolute }),
        };
    }
    if home_roots.iter().any(|root| absolute.starts_with(root)) {
        return Ok(Location { computer: Computer::Home, path: absolute });
    }
    let mut owners = workers.iter().filter(|root| root.path.is_absolute() && absolute.starts_with(root.path)).map(|root| root.id);
    let Some(id) = owners.next() else { return Err(NameError::Unmatched) };
    if let Some(other) = owners.next() {
        let mut ids = [id, other].into_iter().chain(owners).map(str::to_owned).collect::<Vec<_>>();
        ids.sort_unstable();
        return Err(NameError::Ambiguous(ids));
    }
    if id == HOME {
        return Err(NameError::ReservedComputer);
    }
    Ok(Location { computer: Computer::Worker(id), path: absolute })
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Address {
    pub computer: Option<String>,
    pub path: PathBuf,
}

impl Address {
    pub(crate) fn for_agent(
        factory: &Factory,
        agent: &crate::config::AgentConfig,
        here: Option<&str>,
        cwd: &Path,
        text: &str,
    ) -> Result<Self, NameError> {
        let name = parse(text)?;
        let inner = factory.lock();
        let places = crate::runner::places(&factory.home, &inner.config, agent, &[]);
        let mut home_roots = vec![factory.home.root().to_owned(), places.folder];
        home_roots.extend(places.extra_dirs);
        home_roots.extend(places.read_only);
        for project in &inner.config.projects {
            home_roots.push(project.path.clone());
            home_roots.extend(project.folders.iter().map(|folder| folder.path.clone()));
        }
        drop(inner);
        let roots = factory.computers.routing_roots(factory);
        let workers = roots.iter().map(|(id, path)| WorkerRoot { id, path }).collect::<Vec<_>>();
        let executing = here.map_or(Computer::Home, Computer::Worker);
        let Location { computer, path } = resolve(name, executing, cwd, &home_roots, &workers)?;
        Ok(Self { computer: (computer != Computer::Home).then(|| computer.qualifier().to_owned()), path })
    }

    pub(crate) fn qualified(&self) -> String {
        format!("{}:{}", self.computer.as_deref().unwrap_or(HOME), self.path.display())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    const WORKERS: &[(&str, &str)] = &[("prime", "/worker/agents"), ("other", "/worker/agents"), ("unique", "/build/agents")];

    fn address(text: &str, executing: Computer<'_>) -> Result<(String, PathBuf), NameError> {
        let workers = WORKERS.iter().map(|&(id, path)| WorkerRoot { id, path: Path::new(path) }).collect::<Vec<_>>();
        let cwd = Path::new(if executing == Computer::Home { "/home/work" } else { "/worker/agents/me" });
        let location = resolve(parse(text)?, executing, cwd, &["/home".into(), "/worker/agents/local".into()], &workers)?;
        Ok((location.computer.qualifier().to_owned(), location.path))
    }

    #[test]
    fn relative_paths_stay_where_the_agent_works_but_unqualified_home_roots_win() {
        assert_eq!(address("notes", Computer::Worker("prime")), Ok(("prime".to_owned(), "/worker/agents/me/notes".into())));
        assert_eq!(
            address("/worker/agents/local/notes", Computer::Worker("prime")),
            Ok(("home".to_owned(), "/worker/agents/local/notes".into()))
        );
        assert_eq!(address("/build/agents/notes", Computer::Home), Ok(("unique".to_owned(), "/build/agents/notes".into())));
    }

    #[test]
    fn ambiguous_and_unknown_paths_need_an_explicit_owner() {
        assert_eq!(address("/worker/agents/notes", Computer::Home), Err(NameError::Ambiguous(vec!["other".into(), "prime".into()])));
        assert_eq!(address("/build/agents-notes/file", Computer::Home), Err(NameError::Unmatched));
        assert_eq!(address("missing:/home/work/notes", Computer::Home), Err(NameError::UnknownComputer("missing".into())));
        assert_eq!(address("prime:/worker/agents/notes", Computer::Home), Ok(("prime".to_owned(), "/worker/agents/notes".into())));
        assert_eq!(address("home:/worker/agents/notes", Computer::Worker("prime")), Ok(("home".to_owned(), "/worker/agents/notes".into())));
    }

    #[test]
    fn drive_paths_and_colons_inside_paths_are_not_computer_qualifiers() {
        assert_eq!(address("c:/Users/me/notes", Computer::Home), Err(NameError::DrivePath));
        for path in [r"C:\Users\me\notes", "c:/Users/me/notes", "C:notes", "/home/work/draft:notes", "./draft:notes"] {
            assert_eq!(parse(path), Ok(NamedPath::Unqualified(path)));
        }
    }

    #[test]
    fn invalid_computer_spellings_fail_without_using_the_path() {
        for name in ["Home", "HOME", " home", "hоme"] {
            let text = format!("{name}:/not-a-path-to-echo");
            let err = parse(&text).expect_err("not an id");
            assert_eq!(err, NameError::InvalidComputer(name.into()));
            assert!(!err.to_string().contains("not-a-path-to-echo"));
        }
        let text = format!("{}\n:/not-a-path-to-echo", "z".repeat(100));
        let err = parse(&text).expect_err("not an id");
        assert_eq!(err, NameError::InvalidComputer("z".repeat(40)));
    }

    #[test]
    fn a_legacy_worker_called_home_cannot_claim_the_reserved_qualifier() {
        let workers = [WorkerRoot { id: "home", path: Path::new("/worker") }];
        let cwd = Path::new("/home/work");
        let paths = ["/home".into()];
        let explicit = resolve(parse("home:/worker/file").unwrap(), Computer::Home, cwd, &paths, &workers).unwrap();
        assert_eq!(explicit.computer, Computer::Home);
        let inferred = resolve(parse("/worker/file").unwrap(), Computer::Home, cwd, &paths, &workers);
        assert_eq!(inferred, Err(NameError::ReservedComputer));
    }
}
