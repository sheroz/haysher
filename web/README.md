# Web Portal

Haysher's web portal, as a static web app. The pool's binary serves it
on its own listener, built in, and any static host can serve a build of it.
Operators fit the portal's pages to their own needs: each
page is plain HTML, so its wording, its layout, and which of the pool's values
it shows change without touching any JavaScript, and the name, colours, and
logo are a few values to replace. [Pages as HTML](#pages-as-html) and
[Rebranding](#rebranding) say how.

It lives in the Haysher repository, and the binary embeds `src/` as it
is: a change here is a change to the pool's portal. The binary assembles the
pages at startup by the rules of `build.py`, in
[src/portal/site.rs](../src/portal/site.rs), and the two change together; the
e2e suite checks that every file the binary serves is the one `build.py`
writes. [Served by the Pool](#served-by-the-pool) says more.

As a static web app for a Haysher mining pool, it lets miners look up
their devices by Stratum username, watch them live, and see the pool's blocks
and their own balance. Everything it shows comes from the pool's
JSON API, `/api/v1`, called straight from the browser. That makes it a working
reference for anyone building their own front end on that API.

It is plain HTML, CSS, and JavaScript modules, with
[uPlot](https://github.com/leeoniya/uPlot) 1.6.32 vendored for the chart. A
small build, Python's standard library only, puts in the shared header and
footer and the pool's API origin. What it writes is a folder of plain files
that any static host serves as they are: Cloudflare, nginx, Caddy, Netlify,
GitHub Pages, an S3 bucket, or anything else.

## Pages

* `/`: the username lookup, each pool's Stratum URLs, with their host and
  ports apart, and payout rule, the payout terms, the miner settings with the share difficulty floor and ceiling,
  and the V2 authority key, with the next key and its day while a rotation is announced.
* `/fleet.html#<handle>`: every device mining to one address, with a summary per
  pool, live over Server-Sent Events, a hash-rate chart, and the fleet's
  blocks. A lookup saves a new fleet first and leaves a saved one in place; the
  page offers an address switcher and **All fleets**. A shared link stays unsaved until
  **Save to my fleets**. **More fleet actions** shows or copies the full address and offers removal
  from this browser, with a confirmation and an undo action.
  With two or more fleets, `/fleet.html` lists the saved fleets every 30 seconds. It opens
  a single saved fleet directly and shows the lookup with none. **Add a fleet** opens the
  same lookup as on the overview.
* `/worker.html#<handle>`: one device, live, with its name, miner type and protocols above a
  readings card headed by its pool name and status.
  The readings include uptime while connected and last seen while offline. It has a chart, blocks,
  and a link back to its fleet where this browser saved that fleet. While it is
  offline, "Forget" hides it from its fleet page in this browser until it
  connects again, and follows "My fleet" where this browser saved one.
* `/stats.html`: the round, with the group's totals when the pool is in a
  group, the top hashrates by shortened address, the best shares in one card
  with a tab this round and one over the last 24 hours, each with the hashrate
  of the worker that reached it, miner types, and, with a country database,
  countries, refreshed every 30 s; in a group, every instance's together, and
  each region's figures and round start. While the group names its instances,
  the Regions card and the blocks and stats tables label each by its public
  name under "Region".
* `/blocks.html`: the pool's blocks, or in a group every instance's, each with
  its region while the group names its instances. It requests find-time order from
  the group and refreshes when the chain tip moves.
* `/block.html#<hash>`: one block the pool found, linked from each block
  table's hash: the node's answer, its confirmations, its header, and its
  coinbase's text and outputs, each named by role, never by address, read again
  when the chain tip moves; or, for a block whose record retention removed,
  that its record has expired.
* `/balance.html`: a miner's balances, opened with the token the operator gave
  them. The header links it only where the pool has payout terms: a solo pool
  holds no balance.

Each page is one file at the site's root. A host that drops `.html` from
addresses, as Cloudflare and Netlify do, serves them as `/fleet` and so on;
the fragment stays.

A fleet or worker handle travels in the fragment of the address, after the
`#`. A browser never sends the fragment to the server, so the host serving the
site needs no rewrite rule for it, and never learns which fleet anyone opens.

Every page shows a warning while the pool's health check says miners get no
work. After two health checks in a row go unanswered, it says instead that the
pool's status is unknown, with the time of the last check that answered.

The overview's introduction, which holds its one `h1`, comes first, readable
while the API is loading or unavailable. The introduction aligns with the page
content. The lookup fields and button share a row from 800 CSS pixels and
stack on narrow screens.

## Layout

Paths in this README are relative to `web/`.

```text
src/
  index.html       the overview; each other page is a file beside it: fleet.html, …
  404.html         what a host shows for a path that names no file
  partials/        what every page includes: head, header, health notice, footer;
                   the lookup, on the overview and the fleet page;
                   and the hooks a site fills: intro (the pool's name as the
                   overview's h1 here), connect, about, nav-extra,
                   footer-extra, block-missing; and the
                   overview's cards a site may replace: setup, miner-settings,
                   authority-key
  brand.css        the brand colour tokens for dark and light themes
  app.css          shared layout and controls
  js/bind.js       fills a page's HTML from the API's data
  js/common.js     what every page runs: theme button, "My fleet", health, footer
  js/api.js        every call to the pool: fetch, errors, live streams
  js/format.js     how figures read: hashrates, odds, BTC, times
  js/chart.js      the hash-rate chart
  js/monitor.js    share readings and expandable odds on both monitoring pages
  js/blocks.js     the blocks tables
  js/copy.js       the Copy buttons
  js/lookup.js     the username lookup, on the overview and the fleet page
  js/store.js      what this browser keeps: the saved fleets, device names and fleets, the chart range, the stats tab, the theme
  js/theme.js      applies the saved theme before the page paints
  js/pages/        one module per page: reads the API and fills the page
  vendor/          uPlot and its licence
site.json          the pool's name, description, and API origin; optionally the
                   main page's title and the site's own origin
build.py           builds src/ and site.json into dist/
serve.py           local development server
hosting/           optional settings for Caddy, nginx, and Cloudflare
```

Both monitoring pages share the readings, chart and odds partials. Their summaries distinguish
the assigned target, the last accepted difficulty, the best completed-period share in 24 hours
and the best recorded share. A row below the hashrate lines charts refusals by displayed interval.
The range total includes partial end intervals and all plotted pools. Hover or tap the chart,
or focus it and use the arrow keys, to inspect the rates and exact refusal count of an interval.
A disconnected stream keeps the last figures with a warning until a new snapshot arrives.

## Pages as HTML

Each page and its partials supply the markup. The module in `js/pages/` reads the API and fills
the page. For a single-root template, `data-key` on a `data-each` list keeps the same element for
each matching key so a live refresh preserves focus and open details. The page's
elements say which value of the API's data they show:

```html
<td data-bind="hash_rate.10m" data-format="rate"></td>
<a data-href="/worker.html#{handle}"><span data-bind="name"></span></a>
<p data-if="!devices">No device has mined here in the last 7 days.</p>
<div data-if="rule=pooled">…</div>
<tbody data-each="devices"><template><tr>…</tr></template></tbody>
<div data-when="payout_terms"><template><section>…</section></template></div>
```

`js/bind.js` lists every attribute. It sets text, never markup, so nothing the
API sends can inject HTML. The text and layout around the fields are free to
change, and a field can show any value the API sends, written by any function
of `js/format.js`. A page's answers to errors, such as the lookup's refusals,
are HTML too, one element per error code.

Text for a state that may not apply, such as a failed read, an outage, or a
payout status, sits in a `<template>`: `data-when` copies it in while its test
holds, and a `data-state` element shows a copy of its template only while it
is the page's state. The page's HTML then holds no words of a state it is not
in, for a reader or a search engine that does not run its scripts.

The pages' Content-Security-Policy allows no inline script, style attribute,
or `on…` attribute, so a page uses classes from `app.css`, and its module adds
any listener.

## Rules the App Keeps

The API sends raw values, and some of what the portal does is up to the
client. This app keeps the same rules, and an app built on this one should too:

* Odds read as odds, never as a forecast. A window estimate is labelled an
  estimate, credited only if the pool finds a block, never a balance. A
  10-minute hashrate shows "–" while it rests on fewer than 10 shares, too
  few to tell. While its window still fills it shows the engine's figure, the
  work so far over the time so far, marked "measuring" until 10 shares and
  "filling" until the window has filled. The 1-minute and 1-hour hashrates are
  not shown: a minute holds too few shares to read as more than noise, and the
  chart shows the hour.
* Each blocks table shows **Found (UTC)** to the second, with the local equivalent in a tooltip.
  An older group member's missing time reads "–". The block page also shows the local find time and
  gives the header's own time in UTC. Statistics and connection dates use UTC to the minute. Each
  `<time datetime>` carries the full instant. The Fleet and Worker charts label their local zone and
  include the applicable offset at each end of an inspected interval.
* No worker name, address, username, fleet password, or token ever goes into a
  URL. A lookup sends the username and any fleet password in a POST body, and
  the balance sends its token in an `Authorization` header. None is stored. A
  handle goes only in the fragment, which never leaves the browser.
* The worker page shows a device's name only if this browser saved it from the
  fleet page, and links back to its fleet, by the fleet's shortened address,
  only if this browser saved that fleet. Opened anywhere else, it shows no
  address and no fleet.
* The fleets a lookup saved for "My fleet", each by its handle and its
  shortened address, device names and fleets, the devices forgotten, the chart range, the
  stats page's tab, and the theme stay in this browser's `localStorage`. A
  fleet opened from a link is saved only when asked. The pool never names
  "your" fleet.
* Text from the API is never inserted as HTML.
* A stream the pool refuses for too many open streams is retried after 10 s.
  The browser reconnects any other dropped stream on its own.
* Every page carries the risk disclaimer.
* A page's HTML holds the words of a state only while the state applies: a
  failed read, an outage, or a payout status is in a `<template>` until then,
  so a reader or a search engine that runs no script never sees one that does
  not apply.

## Served by the Pool

A Haysher pool serves this app on its `[portal]` listener, as
`http://<host>:8080` in the default config: each file at its own path, `/` the
overview, and any other path the 404 page. It needs no build: the binary holds
`src/` and assembles the pages when it starts. The pages call the pool's own
API, so `site.json`'s `api` does not apply.

Two keys of the pool's config brand it, as `--site` and `--overlay` brand a
build ([A Site Built on This One](#a-site-built-on-this-one)), so one site
directory brands both:

```toml
[portal]
site = "/opt/haysher/site/site.json"
overlay = "/opt/haysher/site/overlay"
```

The pool reads them at startup, so a change takes a restart. Without them, the
portal is Haysher's own, as `site.json` here is.

## Run Locally

The pool serves the app as its binary was built. To work on it, serve `src/`
as it is now, assembled on every request. Start a Haysher pool, as the
[repository's README](../README.md) says, that admits this app's local origin,
in its config:

```toml
[api]
allowed_origins = ["http://localhost:8000"]
```

Then serve the app against it, from the repository's root:

```sh
python3 web/serve.py --api http://localhost:8080
```

Open <http://localhost:8000>. `--api` takes the pool's origin, such as
`http://192.0.2.10:8080` for one on the LAN, without editing `site.json`.
The server needs only Python 3. It assembles each page as `build.py` would, on
every request, so an edit shows on reload. It does not send the headers in
`hosting/`.

## Build

```sh
python3 web/build.py
```

writes the site to `dist/`. In each page, `<!--#include NAME -->` takes
`src/partials/NAME`, and `{{name}}`, `{{title}}`, `{{description}}`, and
`{{connect_src}}` take their values from `site.json`. `api` in `site.json` is
the pool's API origin, such as `https://pool.example.com`; empty, as
`site.json` ships, means the site's own origin, where the host passes
`/api/v1` through to the pool. `--api` overrides it, and `--host cloudflare`
adds that host's `_headers` and writes the pages' links to one another as the
host serves them, `/stats` rather than `/stats.html`. Links the scripts build,
such as to a worker's page, keep `.html`, which the host redirects with the
fragment kept.

Two values of `site.json` are optional:

* `title`: the main page's title, in place of `name`.
* `origin`: the site's own origin, such as `https://pool.example.com`. Each
  page that search engines may index then gets its canonical link, in the
  address form of the host: `/stats` with `--host cloudflare`, which drops
  `.html`, and `/stats.html` otherwise. The fleet, worker, and balance pages
  send `noindex`, since they are personal to one miner, and get none.

### A Site Built on This One

A site keeps its own files outside `web/` and lays them over `src/`, so it
forks no page:

```sh
python3 web/build.py --site ../site/site.json --overlay ../site/overlay
```

`--site` reads that `site.json`. `--overlay` takes a directory shaped like
`src/`: its file replaces `src/`'s of the same path, partials included, and a
file `src/` lacks, such as a page of its own, is added. `serve.py` takes both
options too.

The overview, the header, the footer, and the block page carry hooks for such
a site, each an empty partial here but the intro:

* `partials/intro.html`: the overview's first content, outside its
  data-bound parts, so it reads while the pool cannot be reached.
  It holds the page's one `h1`, `<h1>{{name}}</h1>` here; a site's own intro
  keeps one.
* `partials/connect.html`: right after the overview's lookup, likewise, such as
  a site's own card on how to connect.
* `partials/about.html`: below the overview, likewise.
* `partials/nav-extra.html`: links at the end of the header's nav.
* `partials/footer-extra.html`: extra footer content, preserving the shared disclaimer and credits.
* `partials/block-missing.html`: on a block's page when the pool has no block
  with its hash: where to read what happened to it.

The overview's cards that tell a miner how to connect are partials too, filled here, so a site that gives
the same settings in its own words, such as in its connect partial, can replace them, or empty them:

* `partials/setup.html`: each pool's setup card, its URLs, host, ports, and payout rule.
* `partials/miner-settings.html`: the username, the password, and the share difficulty. A site that
  replaces it keeps an element with `id="miner-settings"` that explains the fleet password: the fleet page
  links to `/#miner-settings`.
* `partials/authority-key.html`: the Stratum V2 authority key, and a coming change of key.

They are inside the overview's data-bound part, so a replacement may bind the pool resource's fields as
they do.

`brand.css` loads before `app.css`; an overlay replaces the theme tokens while keeping shared layout
and controls. Accent-filled buttons and selected tabs use `--bg` for readable labels in both themes.

An empty partial leaves no trace on the page.

## Deploy

The pool's own portal needs no deploy ([Served by the Pool](#served-by-the-pool)).
For a site elsewhere, upload `dist/` to any static host. It needs no rewrite rule: every page is a
file of its own. Each page carries its own Content-Security-Policy
and referrer policy in meta tags. A host that can set headers should add what a
meta tag cannot carry, `frame-ancestors`, `X-Content-Type-Options`, and
`Permissions-Policy`, and `hosting/` has them ready:

* `hosting/caddy/Caddyfile`: a site on the pool's own server, with `/api/v1`
  passed through to the pool. Replace its domain and web root with your own.
* `hosting/nginx/site.conf`: the same for nginx, the API pass-through
  optional.
* `hosting/cloudflare/_headers`: for Cloudflare Pages or Workers static
  assets, and Netlify, which reads the same file. Build with
  `--host cloudflare`.

### The pool's API

The pages call the pool's API in one of two ways:

* **On the site's own origin, through a proxy**, for a site on the pool's own
  server. Leave `api` empty, and have the host pass `/api/v1` to the pool, as
  `hosting/caddy/` and `hosting/nginx/` do. The pool must then trust the
  host's `X-Forwarded-For`:

  ```toml
  [portal]
  trusted_proxy = "127.0.0.1"
  ```

* **On a hostname of its own.** Set `api` in `site.json` to the pool's HTTPS
  origin, since a browser blocks an HTTPS page from calling plain HTTP. The
  pool must list the site's origin, and restart:

  ```toml
  [api]
  allowed_origins = ["https://app.example.com"]
  ```

  The pool then sees each viewer's own address, so its lookup and stream
  limits key on each viewer. Keep the API's hostname DNS-only, or put it
  behind a Cloudflare Tunnel: `cloudflared` reaches the pool from loopback,
  where `[portal] trusted_proxy = "127.0.0.1"` trusts its `X-Forwarded-For`.
  Any other proxy in front of it, such as Cloudflare's without a tunnel,
  would make the pool see the proxy's addresses rather than the viewers'. The
  site itself can sit behind any proxy or CDN.

## Rebranding

Change `name` and `description` in `site.json`, the colour tokens in
`src/brand.css`, and the logo: `src/logo.svg`, a shape the header fills with
the accent colour, so new colour tokens recolour it; `src/favicon.svg`, the tab
icon, whose colours are its own; and `src/logo.png`, the icon for browsers
without SVG ones. To keep them out of `web/`, put them in
an overlay ([A Site Built on This One](#a-site-built-on-this-one)), which the
pool's own portal takes too ([Served by the Pool](#served-by-the-pool)).

## License

[MIT](../LICENSE), as the rest of Haysher. uPlot is MIT-licensed too: see `src/vendor/LICENSE-uPlot`.
