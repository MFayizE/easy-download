# Design: Everyday Essentials

## Stay awake

The daemon holds one request while at least one download runs: `PowerCreateRequest` on Windows, `caffeinate -i -w <pid>` on macOS, `systemd-inhibit` on Linux. The two programs end with the daemon, also after a crash. Setting `keep_awake`, on by default. A server without such a system ignores it.

## Video pages

The routes for videos exist, only the browser uses them. The window for new downloads offers "Look for a video" for any web page, and does it by itself for the well-known sites. When the helper is missing, it says so and leads to the settings.

## Own network

The guard against private addresses protects from pages that send the browser or the daemon into the network at home. A person who types `http://192.168.1.5/film.mkv` knows what this is. So the application allows it for a download when the typed address itself is a private one or a local name (`nas`, `nas.local`), and says so in the window. A public address that leads to a private one stays refused, also after a redirect; then the window offers the permission as a choice. Browser captures and remote callers never get it.

## Logins of sites

The transport asks a small interface for a login when a server answers `401` with Basic or Digest. Logins belong to an origin (scheme, name, port), so nothing goes to another server or from `https` to `http`. After a redirect to another origin, the login of that origin counts. An `Authorization` header of the user goes first. What worked is used for the next requests of the same origin without a new question. When there is no login, the download fails with "The site asks for a name and a password", and the row offers "Sign in…".

The vault keeps `site-login` with the origin as its label. The list of origins is visible, the values are not.

## Proxy

`NetworkSettings` gets `proxy` without its password, which is in the vault. The transport uses it for every request that has none of its own. The guard proxy for the video helper, SFTP and FTPS dial through the same tunnel. Torrents use it as `complete-torrents` says. Addresses in the own network go direct. HTTP/3 is off with a proxy. When the proxy does not answer, the download waits like after a network failure; nothing goes past it.

## Order

`ResumeRequest` gets `place`: `first`, `last`, or `before` another download. The line in memory is the truth; its order is stored as a list and used after a start. Rows say their number in the line.

## Log

One file `downdeck.log` of at most 2 MB and two older ones in the log folder of the platform. The same filter as for the console. Addresses are written without query and login; this is checked by a test over the writer, not left to each message.

## New versions

The application asks through its daemon, so that proxy and network rules count. It reads the public list of releases, takes the highest version of the same kind (a stable one does not get a preview), and shows one quiet line with a link to the release page. A version can be skipped.

## Recycle bin

`IFileOperation` with undo on Windows, `~/.Trash` through the system tool on macOS, the freedesktop.org rules on Linux. A drive without a recycle bin: the application says before that the file is deleted for good. The command line gets `--trash`. Partial files are deleted as before.

## Key

The content script that shows the button on videos already runs on pages. It sees a click with Alt on a link, stops the special meaning that Chrome gives it, opens the link as a normal click, and tells the background script to let the next download of this tab pass for 10 s. Without access to the site the key does nothing, and the keyboard shortcut "bypass next" stays.

## Size of the interface

Each window may have 120,000 B of JavaScript (gzip). The main window has 118,734 B. Savings come first; if they are not enough, the owner decides.
