## ADDED Requirements

### Requirement: Cancel and Delete of a Complete Download
`POST /v1/downloads/{id}/cancel` MUST answer `409` for a `Completed` download and change nothing. `DELETE /v1/downloads/{id}?delete_file=true` SHALL delete the complete file before the row. When the file exists and cannot be deleted, the answer MUST be `409` and the row MUST stay.

#### Scenario: Cancel before delete
- **WHEN** a client cancels a complete download and then deletes it with its file
- **THEN** the cancel is refused, and the file and the row are gone after the delete

#### Scenario: Another program uses the file
- **WHEN** another program has the file open so that it cannot be deleted
- **THEN** the delete is refused, and it works once that program closes the file

### Requirement: A Web Page Is Not a File
When a link leads to a web page, the daemon MUST NOT save it as the file. An answer is a web page when its content type and its first bytes say so, it carries no file name, and neither the chosen name nor the link ends in `.html`, `.htm`, `.xhtml`, `.shtml` or `.mhtml`. The download SHALL become `Failed` with `INVALID_URL` and a sentence that says how to go on. A download that already has bytes SHALL keep them and become `AwaitingRefresh`.

#### Scenario: Sign-in page instead of the file
- **WHEN** the link of `setup.zip` leads to a sign-in page
- **THEN** the download is `Failed`, says that the link opens a web page, and leaves no file

#### Scenario: A file with a wrong content type
- **WHEN** a server sends a ZIP file as `text/html`
- **THEN** the file is saved
