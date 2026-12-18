//! Native Linux file selection through the XDG desktop portal.
use ashpd::desktop::{ResponseError, file_chooser::SelectedFiles};
use clonedrive_core::{Language, TextKey, t};
use std::path::PathBuf;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Selection {
    File(String),
    Cancelled,
    Unavailable,
    Invalid,
}

pub(crate) async fn choose(lang: Language) -> Selection {
    let result = SelectedFiles::open_file()
        .title(t(lang, TextKey::ChooseUpload))
        .accept_label(t(lang, TextKey::FilesUpload))
        .modal(true)
        .directory(false)
        .multiple(false)
        .send()
        .await
        .and_then(|request| request.response());
    let files = match result {
        Ok(files) => files,
        Err(ashpd::Error::Response(ResponseError::Cancelled)) => return Selection::Cancelled,
        Err(_) => return Selection::Unavailable,
    };
    match files.uris() {
        [] => Selection::Cancelled,
        [uri] => local_file(uri.as_str()).await,
        _ => Selection::Invalid,
    }
}

fn local_path(uri: &str) -> Option<PathBuf> {
    let url = url::Url::parse(uri).ok()?;
    if url.scheme() != "file" || url.query().is_some() || url.fragment().is_some() {
        return None;
    }
    url.to_file_path().ok()
}

async fn local_file(uri: &str) -> Selection {
    let Some(path) = local_path(uri) else {
        return Selection::Invalid;
    };
    // The existing Files1 API takes a UTF-8 string. Never silently change a filename.
    let Some(name) = path.to_str() else {
        return Selection::Invalid;
    };
    if !tokio::fs::metadata(&path)
        .await
        .is_ok_and(|meta| meta.is_file())
    {
        return Selection::Invalid;
    }
    Selection::File(name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_local_names_exactly_once() {
        assert_eq!(
            local_path("file:///tmp/Relat%C3%B3rio%20%231%20%2520%2B.pdf"),
            Some(PathBuf::from("/tmp/Relatório #1 %20+.pdf"))
        );
    }

    #[tokio::test]
    async fn accepts_only_existing_local_files() {
        for uri in [
            "https://example.org/a",
            "file://remote/tmp/file",
            "file:///tmp",
            "file:///dev/null",
            "file:///tmp/x%00y",
            "file:///tmp/%FF",
            "file:///etc/hosts?x",
        ] {
            assert_eq!(local_file(uri).await, Selection::Invalid);
        }
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let url = url::Url::from_file_path(&path).unwrap();
        assert_eq!(
            local_file(url.as_str()).await,
            Selection::File(path.to_str().unwrap().to_owned())
        );
    }
}
