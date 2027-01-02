//! Starling: the newest Horizon mods, as playhorizon.dev lists them. Their `.hmod` files are
//! the releases of horizon-rust/horizon-mods (`<id>-<version>` tags); the launcher lists the
//! newest release of each mod and installs it the way a Horizon package is imported: adopted
//! as a Sunrise package (`sunrise_mod_package::horizon::adopt`) into `sunrise-native-mods/`,
//! where the game's Options > Mods Compile takes it.
use super::{FileRef, GAME, Kind, Project, Query, Source, SourceId, Version, download, installed};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The releases playhorizon.dev serves its downloads from, newest first.
const RELEASES: &str =
    "https://api.github.com/repos/horizon-rust/horizon-mods/releases?per_page=100";
/// A mod's page on the site, `<SITE>/<id>`.
const SITE: &str = "https://playhorizon.dev/mods";
/// How long a fetched list is used before it is fetched again.
const FRESH: Duration = Duration::from_secs(600);

/// One release: a mod at a version, with its `.hmod`.
#[derive(Clone)]
struct Release {
    id: String,
    version: String,
    published: String,
    file: FileRef,
}

static LOADED: Mutex<Option<(Instant, Arc<Vec<Release>>)>> = Mutex::new(None);

/// The releases, newest first: the list fetched in the last ten minutes, else fetched again.
fn releases() -> Result<Arc<Vec<Release>>, String> {
    if let Some((at, list)) = LOADED.lock().unwrap().as_ref() {
        if at.elapsed() < FRESH {
            return Ok(list.clone());
        }
    }
    use std::io::Read;
    let response = download::agent(RELEASES)
        .get(RELEASES)
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| match e {
            ureq::Error::Status(code, _) => format!("The new mods list answered {code}."),
            ureq::Error::Transport(t) => format!("The new mods list can't be reached: {t}"),
        })?;
    let mut text = String::new();
    response
        .into_reader()
        .take(8 << 20)
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    let list = Arc::new(parse(&text)?);
    *LOADED.lock().unwrap() = Some((Instant::now(), list.clone()));
    Ok(list)
}

/// The releases in GitHub's answer: `<id>-<version>` tags with a `.hmod` asset whose digest
/// GitHub lists, so the download is checked against it (`download::fetch`).
fn parse(text: &str) -> Result<Vec<Release>, String> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("The new mods list: {e}"))?;
    let mut out = Vec::new();
    for release in value.as_array().into_iter().flatten() {
        let Some(tag) = release["tag_name"].as_str() else {
            continue;
        };
        // The version starts at the last `-` before a digit: `iceandfire-0.2.17`.
        let Some(at) = tag
            .char_indices()
            .rev()
            .find(|(i, c)| *c == '-' && tag[i + 1..].starts_with(|d: char| d.is_ascii_digit()))
            .map(|(i, _)| i)
        else {
            continue;
        };
        let (id, version) = (&tag[..at], &tag[at + 1..]);
        let Some(asset) = release["assets"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|a| a["name"].as_str().is_some_and(|n| n.ends_with(".hmod")))
        else {
            continue;
        };
        let (Some(name), Some(url), Some(size), Some(digest)) = (
            asset["name"].as_str(),
            asset["browser_download_url"].as_str(),
            asset["size"].as_u64(),
            asset["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")),
        ) else {
            continue;
        };
        out.push(Release {
            id: id.to_owned(),
            version: version.to_owned(),
            published: release["published_at"].as_str().unwrap_or_default().to_owned(),
            file: FileRef {
                url: url.to_owned(),
                name: name.to_owned(),
                size,
                sha512: None,
                sha256: Some(digest.to_owned()),
                sha1: None,
                primary: true,
            },
        });
    }
    Ok(out)
}

/// `iceandfire` as a title: the id's words, capitalized. The site's own names aren't in the
/// releases list; the id and version are what the player picks by.
fn title(id: &str) -> String {
    id.split(['_', '-'])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn project_of(release: &Release) -> Project {
    Project {
        source: SourceId::Horizon,
        id: release.id.clone(),
        slug: release.id.clone(),
        title: title(&release.id),
        summary: format!("Newest on playhorizon.dev: {}", release.version),
        author: "Horizon".into(),
        downloads: 0,
        page: format!("{SITE}/{}", release.id),
        icon: None,
        license: String::new(),
        kind: Kind::Mod,
        game_versions: vec![GAME.into()],
        // As the registry's native mods: made for this game, installed for Compile.
        loaders: vec![super::sunrise::LOADER.into(), "hnmod".into()],
    }
}

/// The newest release of each mod, in the order the site's releases come.
fn newest(list: &[Release]) -> Vec<&Release> {
    let mut seen = BTreeMap::new();
    let mut out = Vec::new();
    for release in list {
        if seen.insert(release.id.clone(), ()).is_none() {
            out.push(release);
        }
    }
    out
}

pub struct NewMods;

impl Source for NewMods {
    fn id(&self) -> SourceId {
        SourceId::Horizon
    }

    fn search(&self, query: &Query) -> Result<Vec<Project>, String> {
        if query.kind != Kind::Mod {
            return Ok(Vec::new());
        }
        let text = query.text.to_lowercase();
        Ok(newest(&releases()?)
            .into_iter()
            .filter(|r| {
                text.is_empty()
                    || r.id.to_lowercase().contains(&text)
                    || title(&r.id).to_lowercase().contains(&text)
            })
            .skip(query.offset)
            .take(query.limit.max(1))
            .map(project_of)
            .collect())
    }

    fn project(&self, id: &str) -> Result<Project, String> {
        newest(&releases()?)
            .into_iter()
            .find(|r| r.id == id)
            .map(project_of)
            .ok_or_else(|| format!("{id} isn't on playhorizon.dev."))
    }

    fn versions(&self, project: &Project) -> Result<Vec<Version>, String> {
        Ok(releases()?
            .iter()
            .filter(|r| r.id == project.id)
            .map(|r| Version {
                id: r.version.clone(),
                number: r.version.clone(),
                published: r.published.clone(),
                game_versions: vec![GAME.into()],
                loaders: vec![super::sunrise::LOADER.into(), "hnmod".into()],
                files: vec![r.file.clone()],
                required: Vec::new(),
                blocked: None,
            })
            .collect())
    }
}

/// Installs the newest release of `project` into `home`: downloaded checked against GitHub's
/// digest, adopted as a Sunrise package, and put in `sunrise-native-mods/<id>.hnmod` for the
/// game's Compile, as the registry's native mods are.
pub fn install(
    project: &Project,
    home: &Path,
    progress: &dyn Fn(&str, f32),
) -> Result<Vec<installed::Entry>, String> {
    let list = releases()?;
    let release = newest(&list)
        .into_iter()
        .find(|r| r.id == project.id)
        .ok_or_else(|| format!("{} isn't on playhorizon.dev.", project.title))?;
    let relative = format!("sunrise-native-mods/{}.hnmod", release.id);
    let mut installed_list = installed::Installed::load(home);
    let ours = |e: &installed::Entry| e.source == SourceId::Horizon && e.project == release.id;
    if let Some(old) = installed_list.entries.iter().find(|e| ours(e)) {
        if old.version == release.version && home.join(&old.file).exists() {
            return Ok(vec![old.clone()]);
        }
    }
    let line = format!("{} {}", project.title, release.version);
    let staging = home.join("mod-browser/downloads");
    let path = download::fetch(&release.file, &staging, &|f| progress(&line, f))?;
    let done = (|| {
        if sunrise_mod_package::horizon::holds(&path) {
            sunrise_mod_package::horizon::adopt(&path)?;
        }
        let package = sunrise_mod_package::Package::read(&path)?;
        if package.manifest.id != release.id {
            return Err(format!(
                "it is {}, not {}",
                package.manifest.id, release.id
            ));
        }
        let target = home.join(&relative);
        if let Some(dir) = target.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        fs::rename(&path, &target).map_err(|e| format!("{}: {e}", target.display()))?;
        super::java::set_enabled(home, &release.id, true)?;
        Ok(())
    })();
    if done.is_err() {
        let _ = fs::remove_file(&path);
    }
    done?;
    let entry = installed::Entry {
        source: SourceId::Horizon,
        project: release.id.clone(),
        slug: release.id.clone(),
        title: project.title.clone(),
        kind: Kind::Mod,
        version: release.version.clone(),
        number: release.version.clone(),
        file: relative,
        checksum: format!("SHA-256:{}", release.file.sha256.as_deref().unwrap_or_default()),
        page: project.page.clone(),
        dependency: false,
        verdict: None,
        skipped: Vec::new(),
        namespaces: Vec::new(),
    };
    installed_list.entries.retain(|e| !ours(e));
    installed_list.entries.push(entry.clone());
    installed_list.save(home)?;
    Ok(vec![entry])
}
