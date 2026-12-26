## ADDED Requirements

### Requirement: Video Pages in the Window for New Downloads
The window for new downloads SHALL look for a video on a web page when the user asks for it, and by itself for well-known video sites. It SHALL offer the qualities and SHALL say what is missing when a helper program is needed.

#### Scenario: Link to a video page
- **WHEN** the user puts in the address of a video page and the helper is there
- **THEN** the window shows the title and the qualities, and "Add download" loads the chosen one

### Requirement: Own Network Only on Request
The application SHALL allow a private address for one download when the user typed it as a private address or a local name, and SHALL say so before the download is added. A public name that leads to a private address MUST be refused until the user allows it for this download. Browser captures MUST NOT get this permission.

#### Scenario: File on a NAS
- **WHEN** the user adds `http://192.168.1.5/film.mkv`
- **THEN** the window says that the address is in the own network, and the download works

#### Scenario: Hidden private address
- **WHEN** a public address redirects to a private one
- **THEN** the download is refused with a reason that names the own network

### Requirement: Note About New Versions
The application SHALL look for a newer version at most once a day, and SHALL show it with a link to its page. It MUST NOT load or start anything by itself, MUST send no data about the user, and MUST stop looking when the setting is off.

#### Scenario: Newer version
- **WHEN** a higher version is published
- **THEN** the application shows one line with its number, "What is new" and "Skip this version"

#### Scenario: Switched off
- **WHEN** the setting is off
- **THEN** no request is made

### Requirement: Download Again
A complete or failed download SHALL offer "Download again". It MUST load the file from the beginning as a new row with the same address, folder, name and queue, and MUST NOT overwrite a file that is there.

#### Scenario: File was deleted
- **WHEN** the file of a complete download is gone and the user chooses "Download again"
- **THEN** the file is loaded again
