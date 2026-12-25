# Bundled font

`Manrope-Variable.woff2` is a Latin subset of the variable font Manrope, weights 400 to 800, licensed
under the SIL Open Font License 1.1 (`public/licenses/Manrope-OFL.txt`). The licence declares no
Reserved Font Name, so the subset keeps the name.

| | |
| :--- | :--- |
| Source | `ofl/manrope/Manrope[wght].ttf` in `google/fonts` |
| Commit | `b31870aff700ab7a1d74fa0c6887d95beb9e0037` |
| Source SHA-256 | `3ae11c49db0455a3cc33e37d380f20fdb8c7f8b41dc07625c177e3d87a9d6ae6` |
| Subset SHA-256 | `2864d626cb1b7ac5308ffb4a9bc7835d4565b70d1ed710e11a927cd9843702c8` |
| Subset size | 25,076 B (limit 40,000 B) |
| Tools | Python 3.11, `fonttools` 4.64.0, `brotli` 1.2.1 |

The same commands give the same bytes:

```bash
fonttools varLib.instancer 'Manrope[wght].ttf' wght=400:800 --no-recalc-timestamp -o Manrope-400-800.ttf
pyftsubset Manrope-400-800.ttf \
  --unicodes='U+0020-007E,U+00A0-0131,U+0152-0153,U+0160-0161,U+0178,U+017D-017E,U+0192,U+02C6,U+02DA,U+02DC,U+2013-2014,U+2018-201A,U+201C-201E,U+2020-2022,U+2026,U+2030,U+2039-203A,U+2044,U+20AC,U+2122,U+2190-2193,U+2212,U+2215' \
  --layout-features='kern,mark,mkmk,ccmp,locl,tnum,calt,liga' \
  --name-IDs='0,1,2,3,4,5,6,13,14' \
  --flavor=woff2 --no-recalc-timestamp --output-file=Manrope-Variable.woff2
```

The Windows installer writes its titles with `src-tauri/windows/Manrope-Bold.ttf` (17,360 B), because
Windows cannot read WOFF2. It is the weight 700 of the file above with the characters `U+0020-007E`:
`varLib.instancer` with `wght=700`, `pyftsubset` with the same layout features, and the names
"Manrope", "Bold".

The files here and in `apps/web/src/assets/fonts/` are identical (`npm run tokens:parity` in `apps/web`).
