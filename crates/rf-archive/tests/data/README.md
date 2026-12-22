# Archives the tests come with

They are read by the tests and never by the app, and are not part of any package of it. Everything else the tests
read they make themselves.

| Files | Where they are from |
|---|---|
| `holes-*.tar.gz` | GNU tar 1.35 (`tar -S`), each with another way to list the holes of a file |
| `lzma.zip` | Python's `zipfile` |
| `7z/*.7z` | 7-Zip 23.01, the same six files each time but in `plain`, `noise` and `links`; `locked` and `hidden` have the password `secret`, and `hidden` a locked list (`-mhe=on`) |
| `7z/plain.7z` | 7-Zip 23.01 (`-ms=on -mhc=off`): five small files, with a list that is not packed |
| `7z/noise.7z` | 7-Zip 23.01 (`-ms=on -mtc=off`): `a`, `b` and `c` in one stream, each 1,000 bytes that no packing makes small, so that they are there as they are |
| `7z/links.7z` | 7-Zip 23.01 (`-snl -ms=on`): three files and a link to each, in one stream |
| `rar/old.rar`, `old.r00`, `old.r01` | the writer of the crate `rars` 0.13.5: a set of RAR 2.0 with the old names |
| `rar/*.rar` but those, `rar/bad/*.rar` | the tests of [libarchive](https://github.com/libarchive/libarchive) 3.8.1 (`libarchive/test/test_read_format_*.rar.uu`, decoded); the names are cut to what tells them apart. In `bad` are the ones that once made a reader fail |
| `cab/*.cab` | the same tests of libarchive (`test_read_format_cab_1`, `_2`, `_3` and `_filename_cp932`) |
| `disc/deep.iso.gz`, `disc/udf.iso.gz` | `genisoimage` 1.1.11, with `-R` and with `-udf` |
| `disc/*.iso.gz` but those | the same tests of libarchive (`test_read_format_iso_*.iso.Z.uu`), packed again with gzip |

RAR archives can only be made by RAR itself, which is why real ones are here. Their passwords are `password` (`rar4_*`,
`rar5_*`) and `12345678` (`rar_encryption_*`).

The files of libarchive are under its licence:

> Copyright (c) 2003-2018 <author(s)>
> All rights reserved.
>
> Redistribution and use in source and binary forms, with or without
> modification, are permitted provided that the following conditions
> are met:
> 1. Redistributions of source code must retain the above copyright
>    notice, this list of conditions and the following disclaimer
>    in this position and unchanged.
> 2. Redistributions in binary form must reproduce the above copyright
>    notice, this list of conditions and the following disclaimer in the
>    documentation and/or other materials provided with the distribution.
>
> THIS SOFTWARE IS PROVIDED BY THE AUTHOR(S) ``AS IS'' AND ANY EXPRESS OR
> IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES
> OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE DISCLAIMED.
> IN NO EVENT SHALL THE AUTHOR(S) BE LIABLE FOR ANY DIRECT, INDIRECT,
> INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT
> NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
> DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
> THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
> (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF
> THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
