# Design: Move to the Chosen Drive While Downloading

## Who does what

- The **disk writer** owns both files. `BeginMove` gives it the second one, open and with its final size. From then on it writes every part to both. It copies the older parts in pieces of 1 MiB: whenever it has nothing else to do, and one piece for each 512 KiB that arrive, so that the copy also ends under a fast connection.
- The **daemon** decides. `follow_place` runs beside the transfer and waits for a choice of the user. When the writer says that the second file is whole, the daemon changes the database and then sends `EndMove`, which drops and deletes the first file.

## Why nothing is lost

At every moment the database names a file that has everything:

| Moment | Database names | First file | Second file |
| :--- | :--- | :--- | :--- |
| Copy runs | first | whole | incomplete |
| Copy is whole and written to disk | first | whole | whole |
| Database is changed (one transaction) | second | whole | whole |
| `EndMove` | second | deleted | whole |

Before the database gets new progress, both files are written to the disk. An error of the second file, a pause, a cancellation or the end of the daemon in the first two rows gives the move up: the second file is deleted and the first one is used. The wish of the user stays stored until the download is complete, so `settle_place` moves the file then. A second file that a crash left is deleted before the next move to the same name.

## Names

The second file gets its name under the same lock as a new download. The names of partial files in the database, of moves that run now and of files that exist count as taken, so the windows show the name with its number from the start. A complete file keeps its number, also when a lower one looks free: that one belongs to a download that still runs. The setting "overwrite" does not count for a place that the user chose.

## Free space

`relink` refuses another drive when the whole file does not fit. The check when a download goes on subtracts what the partial file already takes on the drive (`allocated_size`, which counts only the written parts of a sparse file).

## Rejected

- **Pause, copy, resume.** It needs a new request, and a link that works only once would be lost.
- **Wait with the first byte until the user has answered.** The browser gives the download away only when it runs, and the user would wait for nothing in most cases.
