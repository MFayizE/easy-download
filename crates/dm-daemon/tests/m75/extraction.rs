//! Extraction that the user asks for, in the window for a new download or in the list.

use dm_protocol::Redacted;
use dm_protocol::base64;
use dm_protocol::v1::{
    DownloadState, ExtractDownloadRequest, ListFilter, MediaRecipe, PostProcSettingsDto,
    ResumeRequest,
};

use super::support::{Bed, zip};

/// `inside.txt` with the password `open-sesame`, made with 7-Zip.
const LOCKED: &str = "\
UEsDBDMAAQBjAOlemV0AAAAALQAAABEAAAAKAAsAaW5zaWRlLnR4dAGZBwACAEFFAwAADdN89L5WUT+jM1bmiszwwg\
7WG20EadldNScFbYtCbxnLmS+LtFGUkhLguw/+UEsBAj8AMwABAGMA6V6ZXQAAAAAtAAAAEQAAAAoALwAAAAAAAAAg\
AAAAAAAAAGluc2lkZS50eHQKACAAAAAAAAEAGAAHpO20OJTdAQAAAAAAAAAAAAAAAAAAAAABmQcAAgBBRQMAAFBLBQ\
YAAAAAAQABAGcAAABgAAAAAAA=";
/// `inside.txt`, stored, made with 7-Zip.
const SEVEN: &str = "\
N3q8ryccAAQwRnaQEQAAAAAAAABCAAAAAAAAAFFqZv1leHRyYWN0ZWQgY29udGVudAEEBgABCREABwsBAAEBAAwRAA\
gKAQGgPAsAAAUBERcAaQBuAHMAaQBkAGUALgB0AHgAdAAAABkAFQYBACAAAAAAAA==";
const PASSWORD: &str = "open-sesame";
/// 1 MiB behind the archive keeps a `slow` download running for more than a second.
const PADDING: usize = 1024 * 1024;

fn ask(password: Option<&str>) -> ExtractDownloadRequest {
    ExtractDownloadRequest {
        password: password.map(|p| Redacted::new(p.to_owned())),
        background: true,
        ..ExtractDownloadRequest::default()
    }
}

fn stop() -> ExtractDownloadRequest {
    ExtractDownloadRequest {
        media: Some(MediaRecipe::Stop),
        ..ExtractDownloadRequest::default()
    }
}

/// A ZIP file is read from its end, so what stands before it does not matter.
fn padded(archive: &[u8]) -> Vec<u8> {
    let mut file = vec![0; PADDING];
    file.extend(archive);
    file
}

impl Bed {
    fn has_content(&self, folder: &str) -> bool {
        let file = self.files().join(folder).join("inside.txt");
        std::fs::read(file).is_ok_and(|text| text == b"extracted content")
    }

    /// What is planned for the only download.
    async fn planned(&self) -> Option<bool> {
        let filter = ListFilter::default();
        let list = self.client.list_downloads(&filter, Some(10), None);
        list.await.unwrap().items[0].extract
    }

    async fn status(&self, id: &str) -> (String, String) {
        let done = self.finished(id).await;
        (
            done.postproc_status.unwrap_or_default(),
            done.postproc_message.unwrap_or_default(),
        )
    }
}

#[tokio::test]
async fn a_complete_archive_asks_for_its_password_and_opens_with_it() {
    let bed = Bed::new().await;
    bed.site
        .put("/locked.zip", base64::decode::<221>(LOCKED).unwrap());
    let id = bed.add("/locked.zip").await;
    assert_eq!(bed.finished(&id).await.postproc_status, None);

    for wrong in [None, Some("wrong")] {
        bed.client.extract_download(&id, &ask(wrong)).await.unwrap();
        assert_eq!(bed.status(&id).await.0, "needs_password", "{wrong:?}");
        assert_eq!(bed.planned().await, Some(true), "the list says it");
        assert!(!bed.files().join("locked").exists());
    }
    let wish = ask(Some(PASSWORD));
    bed.client.extract_download(&id, &wish).await.unwrap();
    let (status, message) = bed.status(&id).await;
    assert_eq!(status, "extracted", "{message}");
    assert_eq!(message, "Extracted 1 file to the folder locked");
    assert_eq!(bed.planned().await, None);
    assert!(bed.has_content("locked"));
    assert!(bed.files().join("locked.zip").exists(), "the archive stays");
}

#[tokio::test]
async fn the_choice_for_one_download_goes_before_the_settings() {
    let bed = Bed::new().await;
    bed.site.put("/slow.zip", padded(&zip()));
    let id = bed.add("/slow.zip").await;
    let mut wish = ask(None);
    wish.delete_archive = true;
    bed.client.extract_download(&id, &wish).await.unwrap();
    assert_eq!(bed.planned().await, Some(true));
    let (status, message) = bed.status(&id).await;
    assert_ne!(status, "", "{message}");
    assert!(bed.has_content("slow"), "{status} {message}");
    assert!(!bed.files().join("slow.zip").exists(), "the archive goes");
    assert_eq!(bed.planned().await, None, "the plan was used");
    bed.client.delete_download(&id, true).await.unwrap();

    let always = PostProcSettingsDto {
        auto_extract: true,
        ..PostProcSettingsDto::default()
    };
    bed.client.update_postproc_settings(&always).await.unwrap();
    bed.site.put("/slow-2.zip", padded(&zip()));
    let id = bed.add("/slow-2.zip").await;
    bed.client.extract_download(&id, &stop()).await.unwrap();
    assert_eq!(bed.planned().await, Some(false));
    assert_eq!(bed.status(&id).await.0, "");
    assert!(!bed.files().join("slow-2").exists());
}

#[tokio::test]
async fn a_password_for_later_is_never_written_down() {
    let mut bed = Bed::new().await;
    bed.site
        .put("/slow.zip", padded(&base64::decode::<221>(LOCKED).unwrap()));
    let id = bed.add("/slow.zip").await;
    let wish = ask(Some(PASSWORD));
    bed.client.extract_download(&id, &wish).await.unwrap();
    bed.stop().await;
    let mut folders = vec![bed.root.path().join("portable")];
    let mut files = 0;
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            files += 1;
            let bytes = std::fs::read(&path).unwrap();
            let found = bytes
                .windows(PASSWORD.len())
                .any(|w| w == PASSWORD.as_bytes());
            assert!(!found, "the password is in {}", path.display());
        }
    }
    assert!(files > 0, "no database was looked at");

    // The wish itself is kept, and the user is asked for the password again.
    bed.restart().await;
    if bed.detail(&id).await.summary.state != DownloadState::Completed {
        assert_eq!(bed.planned().await, Some(true));
        let _ = bed.client.resume(&id, ResumeRequest::default()).await;
    }
    assert_eq!(bed.status(&id).await.0, "needs_password");
}

#[tokio::test]
async fn the_last_part_extracts_the_set() {
    let bed = Bed::new().await;
    let whole = base64::decode::<115>(SEVEN).unwrap();
    // The second part is slow because of what stands behind the archive.
    let (one, two) = whole.split_at(60);
    let mut two = two.to_vec();
    two.extend(vec![0; PADDING]);
    bed.site.put("/set.7z.001", one);
    bed.site.put("/slow/set.7z.002", two);
    let last = bed.add("/slow/set.7z.002").await;
    let first = bed.add("/set.7z.001").await;
    bed.client
        .extract_download(&first, &ask(None))
        .await
        .unwrap();
    let done = bed.finished(&first).await;
    assert!(!bed.has_content("set"), "too early: {done:?}");
    bed.finished(&last).await;
    assert!(bed.has_content("set"), "{:?}", bed.status(&last).await);
}
