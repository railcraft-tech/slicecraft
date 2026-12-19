# Printer link

Planned. Discover printers on the LAN, upload files, start prints, and read status. A new adapter crate, `crates/link`, implements a `PrinterLink` port in `application`. Commands: `printer discover`, `printer status`, `printer upload`, `printer print`, with MCP tools marked `openWorldHint` and, for `printer print`, `destructiveHint`. The reference is section 5 of `context/knowledge-sources/fdm-3mf.md`.

## Centauri Carbon 2

- Discovery: UDP `{"id":0,"method":7000}` to port 52700; the reply carries `host_name`, `machine_model`, `sn`, `token_status`, `lan_status`.
- Control: MQTT 3.1.1 on port 1883, user `elegoo`, password the access code (default `123456`). Register on `elegoo/<sn>/api_register`, then request on `elegoo/<sn>/<client>/api_request` and read `…/api_response`. Ping every 10 s.
- Upload: `PUT http://<ip>/upload` in 1 MiB chunks with `Content-Range`, `X-File-Name`, `X-File-MD5`, `X-Token`.
- Start: method 1020 with `storage_media: local`, `filename`, and `config.slot_map` — one `{t, canvas_id, tray_id}` per tool the G-code uses. Build the map by matching the project's filament colours and types to the trays from method 2005 (`CANVAS_GET_CHANNEL_INFO`), and let the caller override it.
- Status: method 1002 snapshot, then 6000 deltas merged into it.

## Centauri Carbon (1) and Elegoo resin printers

- SDCP v3: UDP `M99999` to port 3000 for discovery, WebSocket `ws://<ip>:3030/websocket` for control, multipart `POST /uploadFile/upload` for files, Cmd 128 to start. The Saturn 4 Ultra 16K speaks SDCP over Wi-Fi; check which commands its firmware accepts before enabling print start for it.

## Decisions to make

- Crates: `rumqttc` for MQTT, `tungstenite` for WebSocket, `ureq` for HTTP (blocking, as in pcbcraft's adapters), `md-5`.
- Secrets: access codes come from `slicecraft.yaml` (`printers: {name: {host, access_code}}`) or the environment, never from tool arguments that end up in logs.
- Safety: `printer print` requires the file to be on the printer and the printer idle; it reports the slot map it sent.
