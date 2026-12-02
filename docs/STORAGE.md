# SyllaslopOS storage: what is guaranteed today

Status: DRAFT for review. Every statement below was read from
`kernel/user/process.rs`, `kernel/storage/fat.rs` or `kernel/storage/ata.rs`
on the `renaissance` branch, except the items under "Not yet checked".

## How a write reaches the disk

A file opened for writing gets one of 4 write buffers of 1 MiB
(`WBUFS`, `WBUF` in `process.rs`). `write` copies into the buffer.
Nothing reaches the disk until `flush`, which calls
`Fs::write_file(dir, name, data)`.

`close(fd)` calls `flush` and returns its result: 0 on success, or an
errno (`-EIO`, `Full`, and so on) if the disk write failed.

`close_all` (run for a program's remaining files) also calls `flush`,
but it **ignores the result**. A disk error on that path is silent.

## What `write_file` does when the file already exists

In order (`fat.rs`):

1. `write_chain` allocates and writes a complete new cluster chain.
2. The directory entry is rewritten to point at the new chain and size.
3. The old chain is freed.

So the old file stays whole until step 2. A power cut before step 2
leaves the old file intact. A power cut between 2 and 3 leaves the new
file intact and leaks the old clusters. Both outcomes are whole files.

## Proposed definition of "completed write"

A write is completed when `close(fd)` returns a value >= 0. After that:

- the new data and the directory entry are on the ATA medium (the driver
  issues FLUSH CACHE, `0xe7`, after each sector write);
- the file is whole: either all of the new content or, if the disk
  reported an error, an error code from `close`.

Nothing else is promised. In particular, data a program wrote but did
not `close` is not "completed" (see the next section).

## Known gaps (found by reading the code)

1. **Silent loss on exit paths.** `close_all` drops the `flush` result.
2. **A killed writer may replace the file with partial data.**
   `usermode.md` says a buffered file is written when the program ends
   for any reason, including kill. If a program is killed between two
   `write` calls, the partial buffer is flushed over the original. This
   is the main way a routine edit can lose data, and the
   temp-file approach exists to close it.
3. **Leaked clusters on error.** `write_chain` returns `Io` without
   freeing the chain it already allocated (it only frees on `Full`).
   `write_file` also leaks the new chain if the directory update fails.
4. **The two FAT copies are written one after the other** (`fat_set`).
   A power cut between them leaves the copies different.
5. **No `rename` and no `fsync`.**

## Safe save: what is and is not possible now

Writing a temp file in the same folder protects the original from
gap 2: a kill mid-save only damages the temp file. The missing piece is
the last step. Without a `rename` call, publishing the temp file means
copying it over the target, which brings gap 2 back for the copy.

So the editor change should wait for a kernel `rename` (change the name
in the directory entry; a single sector write for a short name). That
is critical-tier work in `kernel/user/process.rs` and
`kernel/storage/fat.rs` and needs the owner's approval.

## Not yet checked

- Which code calls `close_all` on kill, fault and exit.
- Whether `open` without `O_TRUNC` can fail halfway through loading the
  old contents.
- Whether `syl::write_all` issues one `write` or several. If one, the
  kill window in gap 2 is already small.
- Whether `/bin/files` writes files at all (it copies through `cp`).

## Proposed order of work

1. Return the `flush` result from `close_all` where a caller can use it,
   and log it otherwise. Small, kernel tier.
2. Free the allocated chain on every error path in `write_chain` and
   `write_file`. Unit-testable on the host with `RamDisk`.
3. Add a `rename(from, to)` syscall.
4. Switch `/bin/edit` to temp file plus `rename`.
5. Add a host test that kills a writer between two `write` calls and
   checks the original file.
