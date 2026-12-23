# The website's screenshots of Bosco

```sh
(cd acceptance && npm ci)     # once
python3 site/screenshots/take.py <path to bosco>
```

It writes `site/assets/img/bosco-*.webp`, in the light and the dark theme. It needs the same things
as the acceptance journeys (`acceptance/README.md`): `bosco-n1-worker` beside the binary, Node and
Chromium. The data is invented and the model is a fake on loopback; no network is used. The dates in
the pictures are those of the day they are taken. If a picture changes size, update `width` and
`height` in the pages.
