## ADDED Requirements

### Requirement: Options in the Menu on Videos
The menu of the button on videos SHALL offer "Subtitles" and "Thumbnail" for videos that `yt-dlp` loads, and "Playlist" only where the address names one. All of them SHALL be off at first.

#### Scenario: Address without a playlist
- **WHEN** the address of the page names no playlist
- **THEN** "Playlist" MUST NOT be offered, and only one video is loaded
