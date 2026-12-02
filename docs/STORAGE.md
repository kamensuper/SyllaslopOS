# SyllaslopOS storage contract

This document is the authoritative definition of what a "completed write"
means in SyllaslopOS and what the system guarantees after one.  It also
describes the atomic-save pattern used by the editor and the file manager.

---

## Background: how writes work today

A file opened with `O_WRONLY` or `O_RDWR` is assigned one of four 1 MiB
kernel write buffers (`kernel/user/process.rs`, `WBUFS = 4`).  Writes
(`syscall 1 / nr::WRITE`) copy data into that buffer.  The buffer reaches
the disk in one of these situations:

| Trigger | Where |
|---|---|
| Program calls `close(fd)` | `dispatch` → `nr::CLOSE` → `flush(w)` |
| Program calls `exit` | `leave(EXITED)` → cleanup path |
| Program faults (page fault, GPF, divide by zero, …) | fault handler → cleanup |
| Program is killed with `kill PID` or Ctrl+C | `kill` path → `close_all` |

`flush` calls `fat::Fs::write_file`, which writes new clusters to disk and
then updates the directory entry.  It calls `ata::Ata::write` for every
sector, which issues a `FLUSH CACHE` command (`0xe7`) after the data
write so the drive's internal write cache is committed.

---

## The completed-write contract

**A write is completed when `close(fd)` returns a non-negative value.**

That means:

1. All bytes written between `open` and `close` are on the ATA medium.
2. The FAT directory entry points to the new content.
3. A sudden power loss after `close` returns cannot corrupt the written
   data or leave the file in a partially-updated state.

**What is not guaranteed:**

- An interrupted `close` (power loss during `flush`) may leave the file in
  one of two states: the old content (if the directory entry was not yet
  updated) or the new content (if it was).  It will not leave a truncated
  or mixed result, because `write_file` writes the full new cluster chain
  before updating the directory entry.
- There is no fsync.  A program that wants a mid-session checkpoint must
  close and reopen the file.
- Write buffers are shared across all programs (four at once).  `open` for
  writing returns `ENFILE` when all four are in use.
- Files larger than 1 MiB cannot be written (`EFBIG`).

---

## FAT32 and "atomic rename"

FAT32 has no atomic rename operation.  The safe-save pattern used by the
editor and file manager works as follows:

```
1.  Write the new content to   <target>.slctmp   (temp file, same folder).
2.  Verify close() returned >= 0.
3.  Remove the original         <target>          if it exists.
4.  Rename (not yet available)  <target>.slctmp   to  <target>.
```

Until a kernel `rename` syscall exists, step 4 is done by reading the temp
file back and writing it under the final name, then removing the temp file.
This is slower but gives the same safety property: at every point either
the old file or the new file is complete on disk.  A partial failure leaves
`<target>.slctmp` on disk, which the editor will offer to recover on next
open (0.5 work).

**What the pattern guarantees:**

- If the program is killed or crashes before step 2, the original file is
  intact.
- If the program is killed or crashes after step 2 but before step 4
  completes, `<target>.slctmp` exists with the new content and the original
  may or may not be present.  Neither is truncated.
- After step 4 completes, only the new file exists and it is complete.

---

## CI assertion (issue #15 / #18)

The crash-safety test (`make test-storage-crash`, not yet implemented) will:

1. Open a file for writing.
2. Write 128 KiB of a known pattern.
3. Kill the writer process mid-write (before close).
4. Mount the FAT image in the host and verify:
   - The file is either absent or contains the previous content in full.
   - No truncated or zero-filled version exists.

This test covers the kernel flush-on-crash path, not the atomic-save
pattern (that path is exercised by the editor's own save test).

---

## Limitations to fix in later releases

| Limitation | Target |
|---|---|
| No `rename` syscall; safe-save uses copy+delete | 0.5 |
| No `fsync` syscall | 0.5 |
| Four write-buffer limit (ENFILE on the fifth writer) | 0.5 |
| 1 MiB per-file maximum (EFBIG) | 0.7 |
| No journal or log; two-phase write failure leaves `.slctmp` | 1.0 |
