# The website

The same program, built for browsers. It reads the game's files on the visitor's own computer; nothing is uploaded.
Browsers cannot talk to Jagex's server. Without the game's folder the page first downloads the newest
complete English cache of the [OpenRS2 Archive](https://archive.openrs2.org) as one file of about
26 GB (`archive.js`) and keeps about 16 GB of it in the browser's storage; textures in three formats
the program does not need are left out. Single files a folder lacks come from there too
(`LiveSource` in `src/sys/web.rs`), if they fit the version of the game.

    rustup target add wasm32-unknown-unknown && rustup component add rust-src
    cargo install wasm-bindgen-cli --version 0.2.131 --locked
    web/build.sh                 # makes web/dist; "check" only checks, NAMES=1 keeps names for error reports
    python3 web/serve.py         # http://localhost:8123

- `main.js` is the page: input, the folder, downloads, and starting workers. It never waits.
- `worker.js` runs in every worker. One has the window (`src/sys/web.rs`), a few read files, the rest are threads.
- `sound.js` plays what a thread of the program prepares a little ahead.
- `archive.js` downloads a whole cache and keeps it (see above).
- `src/sys` is what differs from a computer, `src/jcache.rs` reads the game's SQLite files.
- `_headers` is for Cloudflare Pages: threads need these two headers. A file there may have at most 25 MB.

Not there yet: writing music as OGG, MP4, opening scenes and parts, bulk export, comparing.
