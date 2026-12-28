# Model libraries

slicecraft searches online model libraries, shows a model's attributes and print details, and downloads its files, so a print can start from a model page:

```sh
slicecraft library search "cable clip"
slicecraft library files https://www.printables.com/model/3161-3d-benchy
slicecraft library fetch makerworld:40146            # downloads need the provider's token
slicecraft library fetch thingiverse:763622 --file '*.stl' -o parts
slicecraft library providers
```

Over MCP these are `library_search`, `library_files`, `library_fetch`, and `library_providers`.

## References

A model is named by its page URL (with or without `https://`) or by `PROVIDER:ID`, as search hits give it:

| Provider | Page URL | `PROVIDER:ID` |
|---|---|---|
| `printables` | `https://www.printables.com/model/3161-3d-benchy` | `printables:3161` |
| `makerworld` | `https://makerworld.com/en/models/40146-benchy` | `makerworld:40146` |
| `thingiverse` | `https://www.thingiverse.com/thing:763622` | `thingiverse:763622` |
| `cults3d` | `https://cults3d.com/en/3d-model/various/some-slug` | `cults3d:some-slug` |
| `meshy` | none | `meshy:<task id>` |
| `printstash` | `<url>/models/42` on your server | `printstash:42` |

Ids are checked: numbers for Printables, MakerWorld, Thingiverse, and PrintStash (`printables:3161-3d-benchy` is `3161`); letters, digits, `-`, and `_` for Cults3D and Meshy.

## Search

`library_search` asks every provider at once and lists the hits provider by provider, each provider's best first (`limit` per provider, 10 by default, at most 50). `provider` picks some. Without it, providers whose search needs a credential that is not set are listed under `skipped` with where to set it; a provider that fails is listed under `errors`, and the others still answer.

| Provider | Searches | Needs |
|---|---|---|
| `printables` | the catalogue | nothing |
| `makerworld` | the catalogue | nothing |
| `thingiverse` | the catalogue | `token` |
| `cults3d` | the catalogue | `username`, `api_key` |
| `meshy` | your own finished tasks among the last 100, whose prompt holds every word (Meshy has no search) | `api_key` |
| `printstash` | your server | `url`, `api_key` |

## Attributes

Every provider fills the same fields where it can; fields it does not give are left out.

- Hits and models: title, author, licence, page, thumbnail, size in mm (PrintStash), likes, downloads, price (`free`; `4.99 EUR`; or, where the provider gives no currency, `12.00 (paid)` or `paid`).
- Models: whether the license allows changed versions (`remixes`, Printables), description (shortened), tags and categories, and print details: layer height, nozzle, infill, supports, raft, parts or plates, print time, filament grams, materials, printer, and `other` for settings the provider words its own way.
- Files: name, size in bytes, and for some, their own print details and size.

| Provider | Print details |
|---|---|
| `printables` | The model's layer heights, nozzles, materials, printer, print time, and weight from its G-codes; each G-code's own |
| `makerworld` | Per print profile (each `.3mf`): print time, filament grams, materials, printer, nozzle, layer height, infill, plates |
| `thingiverse` | The author's "Print Settings" (printer, rafts, supports, resolution, infill, material), read into the fields where they can be (`200 microns` is 0.2 mm); answers that cannot (`Doesn't Matter`) stay as typed in `other` |
| `cults3d` | The author's printing details, as free text in `other` |
| `printstash` | Per file, what the server read from it: size in mm, and for sliced files layer height, nozzle, infill, supports, time, filament, material, printer, slicer |
| `meshy` | None; the task type is a tag |

No provider measures model size except PrintStash: check a download with `mesh_size`.

## Which files

`library_fetch` takes every model file by default, mesh or CAD: STL, 3MF, OBJ with its MTL, AMF, PLY, OFF, GLB, glTF, FBX, USDZ, DAE, Blend, STEP, IGES, 3DM, F3D, SCAD. `file` patterns (`*` and `?`, any case) choose instead, for example `*.stl`, or `*` for everything including archives, G-code, and pictures. Archives are written as they are.

Files go to `output`, else to `<library.output>/<provider>-<id>` (`models/printables-3161`). A remote name keeps only its last path component; names repeated in a model get ` (2)`. Each file is downloaded beside its place and renamed into it, so a failed or cancelled download leaves no half-written file, and stopped past 4 GB or an hour; when one fails part way, the files already written stay and are listed in the notes. No download replaces `slicecraft.yaml` or the secrets file. A size other than the one the provider listed is a warning. The report says for each file whether slicecraft's tools read it (`readable`: STL and 3MF); the others are for other programs or a converter.

MakerWorld lists each print profile as a 3MF named after the profile, and the raw files the designer uploaded. Meshy lists the formats the task made (`<task id>.stl`, `.glb`, ...).

## Cache

Provider replies about a model are kept in `$XDG_CACHE_HOME/slicecraft/library/` (else `~/.cache/slicecraft/library/`), readable only by you. Downloads, requests for download links, searches, logins, replies with errors, and Meshy tasks (they change until done and hold expiring links) are never kept; a kept reply may hold a file's public address (Thingiverse's CDN). `library_files` answers from a reply younger than `library.cache_hours` in `slicecraft.yaml` (24 by default; 0 turns the cache off), which spares the providers' rate limits when a model is looked at again; `refresh: true` asks again. `library_fetch` always asks again, since download links and counts must be fresh, and keeps the new reply. Delete the directory to empty the cache.

## Credentials

Each credential is read from the environment variable `SLICECRAFT_<PROVIDER>_<FIELD>`, else from the secrets file: `SLICECRAFT_SECRETS` names it (an absolute path), else `~/.slicecraft/secrets.json`. Values are trimmed; an empty one counts as unset.

```json
{
  "printables": { "token": "..." },
  "makerworld": { "token": "..." },
  "thingiverse": { "token": "..." },
  "cults3d": { "username": "your-nick", "api_key": "..." },
  "meshy": { "api_key": "msy_..." },
  "printstash": { "url": "http://nas.local:3000", "api_key": "psm_..." }
}
```

`url` is a provider's address: required for PrintStash, and for the others a proxy or a mirror. It lives with the credentials, never in `slicecraft.yaml`: a project file from someone else could otherwise send your tokens to its own server. Tokens go only to the provider's API address; downloads from a CDN or a signed link get none, and redirects drop them.

Keep the file to yourself (`chmod 600`); slicecraft warns when others can read it. Credentials never appear in reports or messages; `library_providers` says which are set.

| Provider | Field | Where it comes from | Needed for |
|---|---|---|---|
| `printables` | `token` | The `auth.access_token` cookie of www.printables.com while signed in (browser developer tools, Storage). It expires; copy it again when downloads are refused | Downloads the official way; search and listing work without, and older uploads download without it (see below) |
| `makerworld` | `token` | The `token` cookie of makerworld.com while signed in. It lasts about three months | Downloads; search and listing work without |
| `thingiverse` | `token` | An app token from thingiverse.com/apps/create | Everything |
| `cults3d` | `username`, `api_key` | Your nick, and a key from cults3d.com/en/api/keys | Everything |
| `meshy` | `api_key` | meshy.ai API settings (Pro plan) | Everything |
| `printstash` | `url`, `api_key`, `username` | Your server's address; a scoped `psm_` key (library read) is enough, an account `psk_` key also needs `username` | Everything |

## Limits of each provider

- Printables and MakerWorld have no public API; slicecraft uses the ones their sites use, and either may change. When Printables drops a field of the print details, the title, license, and files still come, with a note. MakerWorld counts every download and has a daily limit; it may ask for a CAPTCHA after many requests.
- Printables gives download links only to a signed-in account, or to a browser after its human check (Cloudflare Turnstile). slicecraft asks for a link first (with `token` when set); when Printables refuses (HTTP 401 or 403, or no link), it takes a file of an older upload from the address beside its preview picture (`files.printables.com/media/prints/<id>/stls/<folder>/<name>`). That way is unofficial: it steps around Printables' check, the download is not counted for the author, it may go against Printables' terms, and it may stop working. Newer uploads have no such address: without a token, `library_fetch` names their files page to download from in a browser. With a token every file comes the official way.
- Cults3D's API gives files only of your own designs ("the 3D files remain hosted on Cults for legal reasons"). For others, `library_files` lists the design with a note and no files; download them from the page.
- Meshy keeps a task's files 3 days after it finishes. Only formats the task made are listed: text-to-3D makes STL by default, image-to-3D only when asked (`target_formats`).
- Thingiverse allows 300 calls in 5 minutes; Cults3D about 500 a day.
