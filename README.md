# astro-calc-api

[![mirror](https://img.shields.io/badge/mirror-github-blue)](https://github.com/neilg63/astro-calc-api)
[![crates.io](https://img.shields.io/crates/v/astro-calc-api.svg)](https://crates.io/crates/astro-calc-api)
[![docs.rs](https://docs.rs/astro-calc-api/badge.svg)](https://docs.rs/astro-calc-api)

A REST API for astronomical and astrological calculations, built with
[Axum](https://github.com/tokio-rs/axum) on the
[`astro-calc-core`](https://github.com/neilg63/astro-calc-core) library.

Every endpoint is a `GET` that answers for one moment, optionally at one place, and returns
JSON.

## Status: pre-alpha

Endpoints, parameters and response fields may still change.

## Running

The server needs the JPL ephemeris files that `astro-calc-core` reads; see that project's
README for how to fetch them.

```bash
cp env.example .env
```

```bash
cargo run --release
```

Settings come from environment variables. A `.env` file in the working directory is read
at start-up; a variable set in the real environment overrides the same one in `.env`.

| Variable | Default | Meaning |
|---|---|---|
| `ASTRO_DATA_DIR` | `data` | Folder holding the `.bsp` files |
| `ASTRO_STATION_TABLE` | `stations.bin` in the data folder | Pre-computed station table |
| `HOST` | `127.0.0.1` | IP address to listen on |
| `PORT` | `8087` | Port to listen on |
| `MAX_SPREADSHEET_UPLOAD_MB` | `2` | Largest spreadsheet the bulk endpoints accept, in megabytes (fractions allowed, at most 60). A larger file is refused with a 413 |

If the station table (built by the core crate's `build_station_table` example) is present
and matches the ephemeris, station lookups use it; otherwise they are computed live.

## Parameters

All parameters are optional query-string values; each endpoint uses the ones that apply.

**Date and time**

| Parameter | Meaning |
|---|---|
| `dt` | Date-time `YYYY-MM-DDThh:mm:ss`, or any leading part (`1990-08-23T12`, `1990-08-23`). UTC unless an offset is given. Defaults to now. |
| `jd` | Julian Day. Takes precedence over `dt` and ignores the offsets. |
| `scale` | The time scale of every date in the request: `ut` (Universal Time, the default) or `tt` (Terrestrial Time). See [Time scales](#time-scales). |
| `tzos` | Offset of `dt` from UTC in seconds, east positive (`tzs` is an alias). |
| `tzom` | The same offset in minutes. |
| `tzoh` | The same offset in hours; fractions allowed (`5.5`). |
| `dt2`, `jd2` | End of a range, for the endpoints that take one. |
| `days`, `years` | Length of a range or series. |

**Place**

| Parameter | Meaning |
|---|---|
| `loc` | `lat,lng` or `lat,lng,alt` in degrees and metres. |
| `lat`, `lng`, `alt` | Each overrides its part of `loc`. |

A place is required for topocentric positions, horizontal coordinates, angles, houses,
rise and set times and the Indian day.

**What to calculate**

| Parameter | Meaning |
|---|---|
| `bodies` | Comma-separated body keys, e.g. `su,mo,ve,ma`, and the set names `default` and `basic`. See `/bodies`; stars are `hip:NUMBER`. |
| `body` | A single body key. |
| `cs` | Coordinate system: `ecliptic`/`ecl`/`0` (default), `equatorial`/`equ`/`1`, `horizontal`/`hor`/`2`, or `all` for the three together. `eq` is an older name for the same parameter. |
| `ps` | Perspective: where the observer is; see the table below. For the longitude and position endpoints the default is `topo` when a place is given and `geo` when not; elsewhere it is `geo`. |
| `aya` | Ayanamsha keys, comma-separated (`lh`, `kr`, `tc`, ...), or `all`. |
| `sid` | `1` or `true` subtracts the first ayanamsha from ecliptic longitudes. |
| `hsys` | House system letters, comma-separated (`P,K,W`), or `all`. Default `W`. `G` gives the 36 Gauquelin sectors. |
| `num`, `before` | How many items to return, and how many preceding the date. |
| `pd` | Samples per day in `/timeline`. Default 1. |
| `ref` | `mc` or `ic`: the timeline and transit endpoints count from the last solar noon or solar midnight at the place, not from the moment itself; see [Solar time](#solar-time). Needs a place. |
| `stations`, `pheno` | `1` or `true` adds each body's stations, or its phenomena, to `/timeline`; see below. |
| `pheno_pd` | How many times a day `/timeline` works the phenomena out before interpolating them. Default 1; 4 for Mercury and 8 for the Moon. |
| `aspects` | Aspect definitions as `angle:orb` pairs: `0:8,60:6,90:8`. |
| `orb` | One orb for the default aspects (conjunction, sextile, square, trine, opposition). |

**Body sets**

| Name | Bodies |
|---|---|
| `default` | `as` ascendant, `su` Sun, `mo` Moon, `me` Mercury, `ve` Venus, `ma` Mars, `ju` Jupiter, `sa` Saturn, `ur` Uranus, `ne` Neptune, `pl` Pluto, `ke` Ketu, `ra` Rahu |
| `basic` | `default` without `ur`, `ne` and `pl`, as used in Indian astrology |

- `default` is used when no bodies are named in the longitude and position endpoints.
  `core` is its former name and is still accepted for now. A set name can be mixed
  with keys: `bodies=basic,ch`.
- The ascendant (`as`) needs a place. Without one it is left out of a set, and asking for
  it by name is an error.
- Seen from another centre (`ps=helio` and the like) a set gains the Earth (`ea`, after
  Venus) and loses the centre itself, the ascendant and the lunar nodes.
- Ketu is the point opposite Rahu (the true node); when both are asked for it is derived
  from Rahu, not calculated twice.

**Perspectives** (`ps`)

| Key | Name | Observer |
|---|---|---|
| `geo` | `geocentric` | Centre of the Earth |
| `topo` | `topocentric` | A place on the Earth's surface |
| `local` | `local-space-horizon` | A place on the Earth, with positions on the local horizon |
| `helio` | `heliocentric` | Centre of the Sun |
| `seleno` | `selenocentric` | Centre of the Moon |
| `hermeo` | `hermeocentric` | Centre of Mercury |
| `cythero` | `cytherocentric` | Centre of Venus |
| `areo` | `areocentric` | Centre of Mars |
| `jovi` | `jovicentric` | Centre of Jupiter |
| `crono` | `cronocentric` | Centre of Saturn |
| `bary` | `barycentric` | Centre of mass of the solar system |

- Either the key or the name is accepted in `ps`. `geoc` is an older key for
  `geo` that still works.
- `geo` here is the geocentric perspective. It is not the top-level `geo` object of a
  response, which is the place on the Earth (`lat`, `lng`, `alt`). The two never appear at
  the same level: the place is at the top of a response, the perspective key inside a body.
- From a centre other than the Earth, the Earth (`ea`) is a body and is included by
  default. The centre itself and the Earth's lunar nodes and apsides cannot be requested.
- Coordinates from every centre stay on the Earth's ecliptic or equator of date.
- `local` always returns azimuth in `lng`, measured from north through east, and altitude
  in `lat`, whatever `cs` says. Note that `cs=hor` with `ps=topo` counts azimuth from the
  south westwards instead.
- `topo` and `local` need a place. Horizontal coordinates need an observer on the Earth.

**Rise and set options** (`/rise-set`, `/rise-sets`, `/solar-time` and `/indian-day`)

| Parameter | Meaning |
|---|---|
| `disc` | Part of the disc that touches the horizon: `upper`, `center` (default) or `lower`. |
| `refraction` | `1` standard refraction (default), `0` none. |
| `pressure`, `temp` | Air pressure in hPa and temperature in °C, to scale the refraction. Standard is 1010 and 10. |
| `fixed` | `1` uses a fixed mean radius for the Sun and Moon instead of the actual one. |
| `horizon` | Apparent altitude of the horizon in degrees, for a ridge (`2`) or a view downwards (`-1`). |
| `twilight` | `civil`, `nautical` or `astronomical`: the Sun's centre 6°, 12° or 18° below the horizon. Disc, refraction and dip are then not used. |
| `dip` | `1` lowers the horizon by the dip for the observer's altitude (`alt`), taken as height above the surrounding ground or sea. |
| `geoc` | `1` uses geocentric positions, ignoring parallax. |
| `nolat` | `1` places the body on the ecliptic, ignoring its latitude. |
| `hindu` | `1` is the traditional Hindu rising: centre, no refraction, geocentric, no latitude. |
| `mode` | The older numeric presets 0–7; the parameters above override the preset. |

The conventional almanac sunrise and sunset are `disc=upper`. The response's `options`
object shows what the parameters resolved to.

| `mode` | Disc | Refraction | Fixed radius |
|---|---|---|---|
| 0 | upper | yes | no |
| 1, 3 | center | yes | no |
| 2 | center | no | no |
| 4 | lower | no | no |
| 5 | lower | yes | no |
| 6 | upper | no | yes |
| 7 | upper | yes | yes |

The older names are still accepted: `topo=1` for `ps=topo`, and `eq` for `cs` with the same
values (`eq=0`, `eq=1` and `eq=2` for ecliptic, equatorial and horizontal). `cs` wins if both
are given.

### On/off parameters

`sid`, `fixed`, `dip`, `geoc`, `nolat`, `hindu` and `topo` are switches. `1`, `true` and `on`
turn one on; `0`, `false` and `off` turn it off, in any letter case (`sid=1`, `sid=true` and `sid=TRUE`
are the same). Any other value is ignored, as if the parameter had been left out, so its
default applies.

In responses the two angles of a position are named after the coordinate system:

| `cs` | Angles | Speeds |
|---|---|---|
| `ecl` | `lng`, `lat` | `lng_speed`, `lat_speed` |
| `equ` | `ras` (right ascension, in degrees), `dcl` (declination) | `ras_speed`, `dcl_speed` |
| `hor` | `azi` (azimuth), `alt` (altitude) | `azi_speed`, `alt_speed` |
| `all` | all six | all six |

In topocentric mode (`ps=topo` or `ps=local`, and by default whenever a place is given),
`/position`, `/positions` and the extended endpoints add `points`: the ascendant, descendant,
MC, IC, ARMC, nonagesimal, vertex and the other chart angles of the moment and place, as in `/angles`.
The nonagesimal (*vitribha lagna*) is the highest point of the ecliptic, the ascendant − 90°.
It is the midheaven of the equal house systems, and differs from `mc`, which lies on the meridian.
These are tropical longitudes; `sid` does not change them.

`/extended-position` and `/extended-positions` are the same as `/position` and `/positions`
with `cs=all`. `dist` and `dist_speed` (AU) are the same in every system. For an observer on the Earth (`geo`, `topo` or `local`) `cs=all` needs a place, because it includes the
horizon. From any other centre (`helio`, `seleno` and so on) there is no horizon: no place is needed and
`azi`, `alt` and their speeds are `null`. `cs=all` is not available in `/timeline`.

`/extended-pheno` is `/extended-positions` with each body's phenomena nested under `pheno`
(`phase_angle`, `illuminated`, `elongation`, `diameter`, `magnitude`, `tilt`), as seen from
the same perspective; `pheno=1` on either extended endpoint does the same. `pheno` is left
out for a body with no phenomena (a lunar node, for example) and for any body seen from
anywhere but the Earth.

**Several perspectives at once.** `/position`, `/positions`, the extended endpoints and
`/timeline` accept a combined key in `ps`:

| `ps` | Blocks, in order |
|---|---|
| `tg` | `topo`, `geo` |
| `hg` | `helio`, `geo` |
| `htg` | `helio`, `topo`, `geo` |
| `both` | `geo`, `topo` (the older name for `tg`) |

Each body then holds its `key` and one block for each perspective, named by the short key
and with the same fields a single perspective would give:

```json
{ "key": "ma",
  "helio": { "lng": 111.7843, "lat": 1.6333, "ras": 113.8200, "dcl": 23.2878, "azi": null, "alt": null, "lng_speed": 0.4630, "...": "..." },
  "topo":  { "lng": 149.3624, "lat": 2.1383, "ras": 152.2486, "dcl": 13.6971, "azi": 71.4613, "alt": 31.2502, "lng_speed": 0.4036, "...": "..." },
  "geo":   { "lng": 149.3628, "lat": 2.1399, "ras": 152.2496, "dcl": 13.6985, "azi": 71.4613, "alt": 31.2518, "lng_speed": 0.4073, "...": "..." } }
```

In `/timeline` every item has its Julian Day once, as `jd`, and the same blocks:

```json
{ "jd": 2461368.904225,
  "helio": { "lng": 62.1100, "lat": 0.0120, "lng_speed": 1.0445, "lat_speed": -0.0003, "dist": 0.989729, "dist_speed": -0.000175 },
  "topo":  { "lng": 58.5963, "lat": 4.1289, "lng_speed": 18.2197, "lat_speed": -1.6040, "dist": 0.002423, "dist_speed": 0.000046 },
  "geo":   { "lng": 59.0882, "lat": 4.9889, "lng_speed": 14.9937, "lat_speed": -0.1055, "dist": 0.002415, "dist_speed": -0.000018 } }
```

- A combination with `topo` needs a place. `hg` does not.
- A body that cannot be seen from one of the perspectives has no block for it: the Sun
  and the ascendant have no `helio`, the Earth has only `helio`, and the lunar nodes have
  no `helio`.
- With a set of bodies (`default`, `basic`) and a heliocentric block, the Earth (`ea`) is
  added at the end of the list.
- `cs=hor` cannot be combined with a heliocentric block; `cs=all` can, and gives `null`
  for `azi` and `alt` there.
- The top-level `ps` repeats the combined key. `points` are given when there is a place.
- With `sid=1` every `lng` is sidereal. Between `geo` and `topo` the difference is the
  parallax: up to about a degree for the Moon, a few arc-seconds for the planets.
- Other endpoints do not accept a combined key.

## Endpoints

| Endpoint | Returns | Main parameters |
|---|---|---|
| `/` | Service information and the ephemeris date range | |
| `/bodies` | Body keys and whether each is available | |
| `/stars` | The 410 built-in named stars | |
| `/longitude` | One body's ecliptic longitude only | `body`, `ps`, `aya`, place |
| `/longitudes` | Several bodies' longitudes, with the ascendant | `bodies`, `ps`, `aya`, place |
| `/position` | One body's position | `body`, `cs`, `ps`, `aya`, `sid` |
| `/positions` | Several bodies' positions | `bodies`, `cs`, `ps`, `aya`, `sid` |
| `/extended-position` | One body in all three coordinate systems | `body`, `ps`, `aya`, `sid`, place |
| `/extended-positions` | Several bodies in all three coordinate systems | `bodies`, `ps`, `aya`, `sid`, place |
| `/extended-pheno` | The same, with each body's phenomena under `pheno` | `bodies`, `ps`, `aya`, `sid`, place |
| `/timeline` | Positions over a series of times | `bodies`, `days` or `years`, `pd`, `ref` |
| `/ascendant` | The ascendant and the related angles, as `points`. The top-level `ascendant` field is deprecated: read `points.ascendant` | place |
| `/ascendant-timeline` | The ascendant at even steps, as `ascendants` (`jd`, `lng`), from `pdays` days before the moment (default 1) to `days` days after it (default 8), with the `points` of the moment itself | place, `days`, `pdays`, `pd` (samples per day, default 24), `ref` |
| `/angles` | Ascendant, MC, vertex and the other angles | place |
| `/houses` | Angles and house cusps: 12 per system, or 36 for the Gauquelin sectors (`G`), which are numbered clockwise from the ascendant, so their longitudes decrease. With `aya` the cusps are sidereal by the first ayanamsha named (given back as `ayanamsha`, with `sidereal: true`): they move back by its value, and whole-sign houses start at the sidereal sign of the ascendant. The `angles` stay tropical | place, `hsys`, `aya` |
| `/ayanamsha` | Ayanamsha values | `aya` |
| `/rise-set` | Rise, set and meridian transits for the local day | place, `bodies`, rise/set options |
| `/rise-sets` | The same, with lowest and highest altitude, day by day | place, `bodies`, `days`, `pdays`, `ref`, rise/set options |
| `/rise-set-events` | Each body's path over the place for the local day and 12 hours either side, as events with altitude and azimuth | place, `bodies`, `num`, `interval`, `ref`, rise/set options |
| `/solar-time` | Solar noon, the equation of time and apparent solar time at a place, with the local day's rise, set and transits of the Sun and Moon | place, rise/set options |
| `/delta-t` | ΔT at a moment, with the moment in Universal Time and in Terrestrial Time | |
| `/transposed-positions` | Each body's place at a historic moment, carried into the sky of the date, in all three coordinate systems | place, `h_dt` or `h_jd`, historic place, `bodies`, `ps` |
| `/transposed-transits` | Rise, set and meridian transits of those transposed places, day by day | place, `h_dt` or `h_jd`, historic place, `bodies`, `ps`, `days`, `pdays`, `ref`, rise/set options |
| `/stations` | Current speed and retrograde stations | `bodies`, `num`, `before`, or a range |
| `/moon-phases` | The next lunar phases, with the Moon's longitude at each | `num`, or a range; `ps`, `aya` |
| `/eclipses` | Eclipses of the Sun and the Moon, with how each is seen from a place if one is given | `num` and `before`, or a range; `bodies` or `kind`, place |
| `/solar-transits` | Bodies crossing the Sun's disc as seen from the centre of the Earth, the Moon or a planet | `num` and `before`, or a range; `ps`, `bodies` |
| `/tithis` | The lunar days of the Indian calendar, when each begins and the Moon's longitude then | `num`, or a range; `karanas`, `aya` |
| `/nakshatra` | The lunar mansion of the Moon (the birth star) or of other bodies | `bodies`, `aya`, place for `as` |
| `/nakshatras` | The nakshatras a body passes through, with the moment it enters each | `bodies`, `aya`, `num` or an end date |
| `/dasha` | Planetary periods counted from a seed point's nakshatra | `seed`, `system`, `years`, `year_length`, `depth`, `at`, `aya`, place for `as` |
| `/dasha/systems` | The dasha systems with their lords and years, and the seed points | none |
| `/indian-day` | The sunrise-to-sunrise day and its time units | place, rise/set options |
| `/sphutas` | Upagrahas, special lagnas and sphutas, as sidereal longitudes | place, `aya`, `ps`, rise/set options |
| `/greek-lots` | Greek lots (Fortune, Spirit and the lots built on them) | place, `aya`, `ps`, rise/set options |
| `/pheno` | Phase, elongation, diameter, magnitude and axial tilt | `bodies` |
| `/aspects` | Aspects between bodies at one moment | `bodies`, `aspects` or `orb`, `ps` |
| `POST /bulk/...` | Charts and aspect searches over many records, from JSON or a spreadsheet | see [Bulk endpoints](#bulk-endpoints) |

`/timeline` samples positions `pd` times a day over a span given in `days` or in `years`.
`years` is shorthand for that many years of 365.24219 days, rounded up to a whole number
of days: `years=2` is `days=731`. Each item has the Julian Day as `jd` and the same
position fields whichever is used; `span` is always in days.

Two options add to a `/timeline` seen from the Earth (`ps=geo`, `ps=topo` or a combined
key, where they go in the block for the Earth):

- `stations=1` places every sample of a planet or minor body among its stations. Each item
  gains `retrograde` and a `station` object: the `last` station and the `days_ago` it
  fell, the `next` one and the `days_until` it, and the `shadow` the moment lies in, which
  is `pre` from the day the body first reaches the degree it will later turn direct at
  until it turns retrograde, `post` from the day it turns direct until it regains the
  degree it turned back at, and `none` otherwise, which includes the retrograde itself. The body also gets a `stations` list
  beside its `items`: the stations within the span as in `/stations`, each with its `lng`,
  and with two more types, `shadow-start` and `shadow-end`. A retrograde whose shadow
  touches the span is listed whole, so some of its events may fall outside the span.
  Bodies that never station (the Sun, the Moon, the lunar points) are left as they are:
  no `retrograde`, `station` or `stations`. Nothing in these is ever `null`; a field that
  does not apply is left out.
- `pheno=1` adds a `pheno` object to every item of a body that has phenomena:
  `illuminated`, `elongation`, `diameter` and `magnitude`. Here `elongation` is signed:
  positive east of the Sun (an evening object), negative west of it. The phenomena are
  geocentric. They are worked out at a coarser step than the samples and interpolated, and
  agree with `/pheno` to about 0.001° in elongation, a millionth in the illuminated
  fraction and 0.02 in magnitude. `/pheno` gives the exact values for one moment.

```sh
curl 'http://127.0.0.1:8087/timeline?dt=2026-09-28&bodies=me&days=70&pd=4&stations=1&pheno=1&df=iso'
```

Responses that cover a span of time (`/timeline`, `/ascendant-timeline`, `/rise-sets`,
`/stations`, `/moon-phases` and `/tithis`) carry three dates: `date`, the moment asked
about, and `start_date` and `end_date`, the two ends of the span. Each is a full date
object with `jd`, `utc` and `unix`. `end_date` is `null` when the request is open-ended,
e.g. the next `num` tithis.

Each phase of `/moon-phases` has its time, `phase` (1 new moon, 2 first quarter, 3 full
moon, 4 last quarter) and `lng`, the Moon's ecliptic longitude at that moment: tropical, or
sidereal when `aya` names an ayanamsha.

`/eclipses` lists the eclipses of the Sun and the Moon: the next `num` (4 unless given, at
most 200), or all those in a span of up to a century; `before` adds the last few before the
date, ahead of the rest. `next` and `prev` are other names for `num` and `before`, here and
wherever those are read. `bodies` names what is eclipsed, `su`, `mo` or both; `kind` says
the same as `solar`, `lunar` or `all`.

```
/eclipses?bodies=su,mo&dt=2026-12-28T12:00:00&next=2&prev=1
/eclipses?bodies=su&dt=2026-12-28T12:00:00&years=5
```

Each has `kind`, `type`, the time it is greatest and `gamma`: how far the axis of the shadow
passes from the centre of the Earth, or the Moon from the axis of the Earth's shadow, in
radii of the Earth, positive to the north.

| | Solar | Lunar |
|---|---|---|
| `type` | `partial`, `annular`, `total`, `hybrid` | `penumbral`, `partial`, `total` |
| Size | `magnitude`: the part of the Sun's diameter covered where the eclipse is greatest; for a total or annular eclipse, the Moon's diameter over the Sun's | `umbral_magnitude` and `penumbral_magnitude`: the part of the Moon's diameter within each shadow |
| Also | `central`, whether the axis of the shadow meets the Earth; `greatest_at` (`lat`, `lng`) | `penumbral`, `partial` and `total`: when each phase starts and ends (`start_jd`, `end_jd`), or null |
| `local`, with a place | `type`, `magnitude`, `obscuration` (the part of the Sun's disc covered, by area), and `start`, `greatest`, `end`, with `central_start` and `central_end` on the central path: each a time and the Sun's `alt`. Null when the eclipse is not seen there | `visible`, and `start`, `greatest`, `end`: each a time and the Moon's `alt` |

A magnitude of 1 or more is a complete eclipse. The Earth's shadow is given the traditional
radii, enlarged by a fiftieth for the atmosphere: catalogues that follow Danjon's rule give
lunar magnitudes up to about 0.03 different. Local times of a solar eclipse take the Moon as
a smooth sphere, and altitudes are without refraction.

`/solar-transits` lists bodies crossing the Sun's disc as seen from the centre of another
body, named by `ps`: `geo` (the default), `seleno`, `hermeo`, `cythero`, `areo`, `jovi` or
`crono`. There is no such view from the Sun, nor from a place on the Earth. `bodies` are
those looked for; without it, every planet that can come between that vantage point and the
Sun. The Earth (`ea`) and the Moon (`mo`) cross the Sun from Mars and beyond, and the Earth
from the Moon, when they are named. From the Earth the Moon is not among them: that is a
solar eclipse. The search gives the next `num` (4 unless given) within five centuries, or
all those in a span of up to five centuries, with the last `before` ahead of them, and stops
where the ephemeris does.

Each has `key`, the time it is greatest, and:

| Key | Meaning |
|---|---|
| `kind` | `transit` when the body looks smaller than the Sun; `eclipse` when it looks larger, as the Earth does from the Moon |
| `type` | A transit is `full` (the whole body on the Sun) or `grazing`; an eclipse `total` or `partial` |
| `separation`, `sun_radius`, `body_radius` | At the greatest, in degrees: the centres' distance apart and the two apparent radii |
| `magnitude` | The part of the Sun's diameter covered: for a full transit the body's diameter over the Sun's, 1 or more for a total eclipse |
| `obscuration` | The part of the Sun's disc covered, by area |
| `start_jd`, `end_jd` | When the discs first and last touch |
| `inner` | When the smaller disc is first and last wholly within the larger (`start_jd`, `end_jd`), or null |

`/rise-set-events` gives each body's path over a place as a list of `events`, for drawing or
animating it. It covers the local day of the date with about 12 hours either side, 48 hours
or so: `start_date` and `end_date` are the ends of that span and `day_start` the start of
the day. The events are the body's risings, settings and meridian transits. The list opens
with the last of them at or before the start of the span and closes with the first at or
after its end, so each period between two events is whole. Between them come steps, `num`
to a day (default 120, one every 12 minutes; from 2 to 1440), shared among the periods by
their lengths so that the steps are close to even and one falls exactly on each event.

| Field | Meaning |
|---|---|
| `jd` | The moment, or as `df` asks |
| `type` | `mc`, `set`, `ic` or `rise` for the event itself; `mc_progress`, `set_progress`, `ic_progress` or `rise_progress` for a step after it |
| `progress` | How far through the period that event opened, from 0 at the event to just short of 1 |
| `alt` | Geometric altitude in degrees, as seen from the place: no refraction is added, so at a rising or setting it is a little below 0 |
| `azi` | Azimuth in degrees from north through east, as seen from the place |
| `lng`, `lat` | Geocentric ecliptic longitude and latitude: tropical, or sidereal when `aya` names an ayanamsha |
| `phase` | The Moon only, and only when the Sun is among the bodies too: the phase in force, 1 from the new moon, 2 from the first quarter, 3 from the full moon, 4 from the last quarter |
| `phase_minutes` | With `phase`: the minutes since that phase began |

Where a body neither rises nor sets there are only `mc` and `ic`.

`interval` chooses how the steps are spaced:

| `interval` | Steps | `num` |
|---|---|---|
| `even` (default) | As near even in time as the events allow, one on every event | Steps to a day: 120 by default |
| `ghati` | Sixtieths of each day from one rising to the next, about 24 minutes | 60, or a multiple of 60 to cut each ghati finer |
| `muhurta` | Fifteenths of the time from rising to setting, and of the time from setting to rising: unequal unless day and night are | 30, or a multiple of 30 |

With `ghati` the list runs from the rising before the span to the one after it, and every
step is a `rise_progress`, its `progress` the fraction of the day gone since that rising:
ghatis ÷ 60. With `muhurta` the steps are `rise_progress` by day and `set_progress` by night.
The other events (`mc`, `ic`, and with `ghati` the `set`) fall between steps and stay in the
list at their own times, each with how far through that period it falls as its `progress`.
A body that does not rise and set in the span has no ghatis or muhurtas: its steps are
even, and its own `interval` says so. The same applies to the Moon and the planets, whose
"days" run from their own risings. The
rise/set options decide when `rise` and `set` fall, as in `/rise-set`.

```json
{ "key": "su", "events": [
  { "jd": 2457190.6241392, "type": "mc", "progress": 0.0, "alt": 78.67, "azi": 180.0, "lng": 85.34, "lat": 0.0 },
  { "jd": 2457190.6325217, "type": "mc_progress", "progress": 0.0278, "alt": 78.37, "azi": 193.9, "lng": 85.35, "lat": 0.0 },
  { "jd": 2457190.9259150, "type": "set", "progress": 0.0, "alt": -0.87, "azi": 299.5, "lng": 85.63, "lat": 0.0 }
] }
```

**Time format.** The dates that head a response (`date`, `start_date`, `end_date` and the
like) are always whole date objects: `{ "jd": …, "utc": …, "unix": … }`. In listings each
time is given in one form, which `df` chooses, on every endpoint:

| `df` | A date object in a listing, such as `rise` | A time given alone |
|---|---|---|
| `jd` (default) | `{ "jd": 2450094.97569 }` | `jd`, `start_jd`, `end_jd` |
| `iso` | `{ "utc": "1996-01-12T11:25:00Z" }` | `utc`, `start_utc`, `end_utc` |
| `unix` | `{ "unix": 821445900 }` | `unix`, `start_unix`, `end_unix` |
| `all` | `{ "jd": …, "utc": …, "unix": … }` | as `jd` |

Events that carry their time among other fields (a station, a tithi, a moon phase) have
that one key in the same way. `utc` is a UTC date-time ending in `Z`; `unix` is in whole
seconds, so multiply by 1000 for JavaScript.

`/rise-sets` covers the local days from `pdays` before the date (default 1) up to `days`
after it (default 8): nine days by default. The default bodies are the Sun, Moon and the
five classical planets. For each body and day it returns `day_start`, `rise`, `mc`, `set`
and `ic` as Julian Days (UT), and `alt_min` and `alt_max`, the geometric altitudes in
degrees at the lower and upper transit. A time is `null` when the event does not happen
that day, e.g. the Sun in polar winter. At most 20,000 body-days per request.

### Solar time

`/solar-time` gives time by the real Sun at a place, with the Sun's and the Moon's events
of the local day.

| Field | Meaning |
|---|---|
| `day_start` | Local mean midnight, the start of the local day |
| `solar_noon` | The Sun's upper meridian transit of that day: where it stands highest, whether or not that is above the horizon |
| `equation_of_time` | Minutes: apparent solar time less mean solar time. Positive when solar noon comes before 12:00 local mean time (about +16 in early November, −14 in mid-February) |
| `apparent_solar_time` | Hours from 0 up to 24 at the moment asked about, by the real Sun: 12 at solar noon |
| `mean_solar_time` | The same by the mean sun: Universal Time plus the longitude at four minutes a degree |
| `is_day_time` | Whether the Sun is up at the moment asked about |
| `bodies` | The Sun (`su`) and the Moon (`mo`), each with the fields of `/rise-set` |

The local day is the mean solar day of the longitude, not the civil day of a time zone.
The Moon's day is about 24 hours 50 minutes, so on some days it has no rising or no upper
transit; the time given is then the next one, on the following day.

**A series from solar noon or midnight.** The timeline and transit endpoints normally count
from the exact moment asked about, or from local mean midnight. With `ref` they count from a
moment the Sun fixes at the place:

| `ref` | The series counts from |
|---|---|
| `mc` (or `noon`) | the last solar noon at or before the moment |
| `ic` (or `midnight`) | the last solar midnight at or before the moment |

That moment takes the place of the one asked about throughout: it is the `date` of the
response, and everything else follows from it. Every request made during the same solar day
therefore gets the same response, which can be cached until `next_ref_date`, the following
solar noon or midnight. The response also has `ref`, the key in force. No calendar date is
involved, so places near the date line need no special care.

| Endpoint | With `ref` |
|---|---|
| `/timeline` | The samples run from the reference moment |
| `/ascendant-timeline` | The samples run from `pdays` before the reference moment; `points` are its angles |
| `/rise-sets` | Each day runs from one solar noon (or midnight) to the next: the Sun's own, so a few seconds under or over 24 hours apart. Each event is the first after the day's start; for the Sun, the `mc` (or `ic`) is the start itself |
| `/rise-set-events` | The day the path is built round begins at the reference moment, not at local mean midnight |
| `/transposed-transits` | The days begin at the same solar noons or midnights as in `/rise-sets` |

`/rise-set` and `/solar-time` always describe the local mean day.

```
/timeline?dt=2024-11-04T05:00:00&loc=-36.85,174.76&bodies=su,mo&days=2&pd=24&ref=mc
/rise-sets?dt=2024-11-04T05:00:00&loc=-36.85,174.76&days=7&pdays=0&ref=ic
```

### Time scales

Dates are in Universal Time unless `scale=tt` says they are in Terrestrial Time.

- **Universal Time** follows the rotation of the Earth. Civil date-times are in it, to within a second.
- **Terrestrial Time** is the uniform scale that ephemerides are tabulated in. It is ahead of Universal Time by ΔT: about 69 seconds now, half an hour in the year 1000, hours in antiquity.

`scale=tt` applies to every date of the request: `jd`, `dt`, `jd2`, `dt2`, `at`, `h_jd` and `h_dt`. Offsets apply as usual. The dates of a response are always in Universal Time, so the `date` that heads it shows the moment the request was read as. In a bulk request each record may carry its own `scale`.

Use it for a moment known in Terrestrial Time, such as one taken from an ephemeris service or a table of eclipses.

**ΔT in a response.** With `scale=tt`, each date that heads the response (`date`, `start_date`, `end_date` and the like) also says how it relates to Terrestrial Time:

```json
"date": { "jd": 2451544.999261232, "utc": "2000-01-01T11:58:56Z", "unix": 946727936, "jd_tt": 2451545.0, "delta_t": 63.83 }
```

`delta_t` is ΔT = TT − UT in seconds, and `jd_tt` the moment as a Julian Day in Terrestrial Time: the value the request gave. Without `scale=tt` neither is included, and the times of listings are never changed. For ΔT at a date in Universal Time, ask `/delta-t`.

`scale=tt` is accepted only within the supported range of ΔT, which `/delta-t` gives as `range_start` and `range_end`: from 720 BC to a century past the last observed value. Outside it the request is refused with a 400, because the two scales cannot be related there with any confidence. A date in Universal Time is answered at any date the ephemeris covers, as before.

`/delta-t` gives ΔT at a moment:

| Field | Meaning |
|---|---|
| `date` | The moment in Universal Time |
| `scale` | The scale the request was written in: `ut` or `tt` |
| `jd_tt` | The Julian Day of the moment in Terrestrial Time |
| `delta_t` | Seconds Terrestrial Time is ahead of Universal Time |
| `basis` | What the value rests on: `historical` (a model fitted to old records, 720 BC to 1657), `observed`, `forecast` (up to a century past the last observed value) or `extrapolated` (outside the supported range) |
| `observed_until` | The moment of the last observed value |
| `range_start`, `range_end` | The supported range: 720 BC to a century past the last observed value |

ΔT is measured, not computed, so it is exact only where it has been observed. Models of the distant past differ by minutes, and a forecast grows less sure with every year.

### Tithis and karanas

A tithi is one of thirty equal 12° steps of the Moon − Sun elongation, numbered from the new
moon. `/tithis` lists them with the moment each begins, opening with the tithi in force at
the date. It gives `num` of them (default 30, one lunar month), or all those up to an end
date (`dt2`, `jd2`, `days` or `years`). Each item has the moment (`jd`, or as `df` asks) and:

| Field | Meaning |
|---|---|
| `num` | 1 to 30, from the new moon |
| `paksha` | `shukla` (waxing, 1 to 15) or `krishna` (waning, 16 to 30) |
| `day` | The day within the paksha, 1 to 15 |
| `phase` | The Moon phase in force as it begins: 1 from the new moon, 2 from the first quarter, 3 from the full moon, 4 from the last quarter |
| `phase_offset` | How many karanas (half tithis) into that phase it begins, 0 to 14: 0 for the 1st and the 16th, which begin at the new and the full moon. It rises by 2 from one tithi to the next: 0, 2 … 14 for tithis 1 to 8, then 1, 3 … 13 for tithis 9 to 15 |
| `lng` | The Moon's ecliptic longitude as it begins: tropical, or sidereal when `aya` names an ayanamsha |

With `karanas=1` the list is of karanas instead, the sixty halves of the tithis, in a
`karanas` array: `num` (1 to 60), `key` (`bava` to `kimstughna`), `tithi`, `half` (1 or 2), `lng`, `phase` and
`phase_offset`, which here counts 0 to 14 within each phase: it is 0 for the 1st, 16th, 31st
and 46th karanas, which begin at the new moon, first quarter, full moon and last quarter.

The quarters fall in the middle of the 8th and the 23rd tithi, at no boundary. A separate
`phases` array holds the phases within the span of the list that none of its items begins
at, each with its time, `phase` and `lng` as in `/moon-phases`: the quarters for tithis, and
none for karanas, where the array is empty.

The response also gives the `elongation` at the date and the `tithi` and `karana` then in
force.

Tithis are geocentric, so the times are the same everywhere on Earth and no place is needed.
They are a difference of two longitudes, so no ayanamsha is involved either. A tithi lasts
from about 19 to 26 hours and may begin at any time of day; the tithi of a calendar day is by
custom the one in force at local sunrise, which this endpoint does not work out.

### Nakshatras

The 27 nakshatras divide the sidereal zodiac into equal parts of 13°20′ from 0° Aries, each
of four padas of 3°20′. `/nakshatra` gives the one the Moon is in at the date, which at a
birth is the birth star. `bodies` asks for others instead, the ascendant (`as`) among them
when a place is given. Each item has the body's `key`, its sidereal `lng`, and:

| Field | Meaning |
|---|---|
| `num` | 1 (Ashwini) to 27 (Revati) |
| `pada` | The quarter within it, 1 to 4 |
| `lord` | The key of its ruler in Vimshottari order: `ke`, `ve`, `su`, `mo`, `ma`, `ra`, `ju`, `sa`, `me`, three times round |
| `degrees` | How far into it the longitude is, from 0 up to 13°20′ |
| `fraction` | The same as a part of the whole, 0 to 1 |
| `start_jd` | The moment the body came into the nakshatra, as a Julian Day |
| `end_jd` | The moment it leaves it |

The result depends on the ayanamsha: the first key in `aya`, or True Citra (`tc`) when none
is given. The response says which was used and its value. Positions are geocentric.

`start_jd` and `end_jd` bound the body's present stay: about a day for the Moon, a fortnight
for the Sun, years for the outer planets. A planet that turns retrograde may leave by the
boundary it came in at, so the stay is the unbroken time in the nakshatra round the date,
not the whole of a passage through it. Each is looked for over forty years either side and
is `null` if not found in that time, or if the ephemeris ends first. The ascendant has
neither field.

`/nakshatras` lists the nakshatras a body passes through, the Moon unless `bodies` names
others; each body has its own `items`. A list opens with the nakshatra in force at the date
and gives `num` of them (default 27, once round the zodiac for the Moon), or all those up to
an end date (`dt2`, `jd2`, `days` or `years`). Each item has:

| Field | Meaning |
|---|---|
| `num`, `lord` | As above |
| `start_jd` | The moment the body enters it, as a Julian Day. Each ends where the next begins |
| `direct` | `false` where the body enters it moving backwards, at its end |

The first item's `start_jd` is before the date: it is when the nakshatra in force began.
The Moon and the Sun go through them in order. A planet that turns retrograde steps back
into the one before and later forward again, so a nakshatra can appear more than once, and
each entry counts towards `num`. A list holds 2,000 items at most, and a search by `num`
stops forty years after the date, so a slow planet may return fewer than asked for. The
ascendant cannot be listed.


### Upagrahas, special lagnas and sphutas

`/sphutas` gives, for a moment at a place, three lists of calculated points of Indian
astrology. A place is required, since all of them depend on the local sunrise or the
ascendant. Every longitude is sidereal by the first key in `aya`, or True Citra (`tc`) when
none is given. Positions are geocentric unless `ps=topo` asks for them as seen from the place.

```
/sphutas?dt=1966-07-18T15:00:00&loc=49.78,12.3
```

Each item has a `key` and its `lng`. Display names are left to the client, which can translate or transliterate them by key.

**`upagrahas`.** The daylight (sunrise to sunset) or the night (sunset to the next sunrise),
whichever the moment falls in, is divided into eight equal parts. By day the first belongs to
the lord of the weekday and the rest follow in weekday order (`su`, `mo`, `ma`, `me`, `ju`,
`ve`, `sa`), with one part left without a lord; by night the first belongs to the lord of the
fifth weekday counted from the day's own. An upagraha is the ascendant at a moment within its
lord's part. Each item also has `lord`, `part` (1 to 8) and `date`, that moment.

| Key | Lord | Moment within the part |
|---|---|---|
| `gulika` | `sa` | Its start |
| `mandi` | `sa` | Its middle |
| `kala` | `su` | Its middle |
| `mrtyu` | `ma` | Its middle |
| `yamaghantaka` | `ju` | Its middle |
| `ardhaprahara` | `me` | Its middle |

**`lagnas`.**

| Key | How it is made |
|---|---|
| `sri_lagna` | The ascendant plus the part of its nakshatra the Moon has travelled, as that part of 360° |
| `indu_lagna` | The values of the lords of the ninth signs from the ascendant and from the Moon are added (Sun 30, Moon 16, Mars 6, Mercury 8, Jupiter 10, Venus 12, Saturn 1); the remainder after twelves is counted in signs from the Moon's own, and the Moon's degree within its sign is kept |
| `ghati_lagna` | The Sun's longitude at sunrise plus five turns of the zodiac per day |
| `bhava_lagna` | The same, one turn per day |
| `hora_lagna` | The same, two turns per day |
| `varnada_lagna` | From the signs of the ascendant and `hora_lagna`, counted from Aries when odd and back from Pisces when even: added if both are odd or both even, otherwise subtracted. The ascendant's degree within its sign is kept |

The three lagnas that start from the Sun at sunrise advance in proportion to the day from
sunrise to sunrise (`day.progress`), not by clock time.

**`sphutas`.** Sums of longitudes, taken round the circle.

| Key | Sum |
|---|---|
| `yogi_sphuta` | Sun + Moon + 93°20′; with its `nakshatra` and that nakshatra's `lord`, the yogi |
| `avayogi_sphuta` | `yogi_sphuta` + 186°40′; with `nakshatra` and `lord`, the avayogi |
| `bija_sphuta` | Sun + Venus + Jupiter |
| `ksetra_sphuta` | Moon + Mars + Jupiter |
| `prana_sphuta` | 5 × ascendant + Gulika |
| `deha_sphuta` | 8 × Moon + Gulika |
| `mrtyu_sphuta` | 7 × Gulika + Sun |
| `tri_sphuta` | Ascendant + Moon + Gulika |
| `catu_sphuta` | `tri_sphuta` + Sun |
| `panca_sphuta` | `catu_sphuta` + Rahu (the true node) |
| `bhrgu_bindu` | The plain mean of the Moon's and Rahu's longitudes, (Moon + Rahu) / 2 |

The response also has:

| Field | Meaning |
|---|---|
| `day` | The sunrise-to-sunrise day: `rise`, `set`, `next_rise`, `is_day_time`, `weekday` (Sunday 0, by the local date of the sunrise), `progress`, `part_length` in days and `part_lords`, the lords of the eight parts in order (`""` for the one without) |
| `sources` | The sidereal longitudes used: `as`, `su`, `mo`, `ma`, `ve`, `ju`, `ra` and `sun_at_sunrise` |
| `yoga` | The yoga in force: `num` (1 to 27), the `sum` of the Sun's and Moon's longitudes it is counted on, and the `fraction` of it that has passed |
| `santana_tithi` | The tithi (1 to 30) of five times the Moon's elongation from the Sun |

Sunrise and sunset follow the rise/set options, as for `/indian-day`. The rules are those
of one tradition and have variants: some treat Gulika and Mandi as one point, define
`tri_sphuta` as the sum of the prana, deha and mrtyu sphutas, or take `bhrgu_bindu` as the
middle of the shorter arc. These are not offered as options yet.

### Dashas

A dasha system shares a span of years among a cycle of lords. The nakshatra of a seed point
picks the lord in force at the date and how much of its period has already passed, so the
cycle begins before the date. Every period divides again among the whole cycle, beginning
with its own lord, each lord taking its share of the years, down to five levels.

`/dasha` takes:

| Parameter | Meaning |
|---|---|
| `seed` | The point counted from, a body key: `mo` (default), `su`, `ma`, `me`, `ju`, `ve`, `sa`, `ra`, `ke`, or `as` with a place |
| `system` | A key from `/dasha/systems`; `vimshottari` by default |
| `years` | The span the cycle is scaled to, 0.5 to 120; the system's own span by default |
| `year_length` | Days in a year, 365.242199 by default |
| `depth` | Levels returned, 1 (default) to 3 |
| `at` | A Julian Day or date-time: adds `active`, the period in force then on each of the five levels |
| `aya` | The ayanamsha, True Citra by default |

The response has:

| Field | Meaning |
|---|---|
| `seed` | `key`, `lng` (sidereal), `nakshatra` in the system's `scheme` (27, or 28 with Abhijit as 22) and `fraction`, the share of the first lord's arc already behind it, 0 to 1 |
| `system` | `key`, `base_years`, `years`, `scale` (`years` / `base_years`), `year_length`, `levels` and `lords`, the cycle in order as `key` and unscaled `years` |
| `start_jd`, `end_jd` | The whole cycle, as Julian Days |
| `balance_years` | What is left of the first period at the date |
| `periods` | The first level, from the period in force: `key`, `start_jd`, `end_jd`, and `children` down to `depth` |

Only `depth` levels are sent, since a full tree runs to tens of thousands of periods. A
client divides any period itself: its children are the whole of `lords`, beginning with the
period's own lord, and each lasts the period's length × that lord's `years` / `base_years`.

The systems are Vimshottari and its Utpanna, Kshema and Adhana variants (counted from the
5th, 4th and 8th nakshatra from the seed's), Ashtottari, Shodshottari, Shashtihayani,
Dvadashottari, Panchottari, Shadabtika, Chaturashitisama, Dvisaptisama and Shadtrimshasama.
Ashtottari and Shashtihayani count 28 nakshatras, each lord ruling a run of three or four.

### Transposed positions and transits

`/transposed-positions` and `/transposed-transits` take where each body stood at a historic
moment, typically a birth, and treat that ecliptic longitude and latitude as a fixed point
in the sky of the date and place asked about.

| Parameter | Meaning |
|---|---|
| `dt` or `jd`, and `loc` (or `lat`, `lng`, `alt`) | The target moment and place. The place is required. |
| `h_dt` or `h_jd` | The historic moment. Required. `h_dt` takes the same offset as `dt`. |
| `h_loc` (or `h_lat`, `h_lng`, `h_alt`) | The historic place. |
| `ps` | `topo`: the historic positions are seen from the historic place, the default when one is given. `geo`: from the centre of the Earth, the default without one. |
| `bodies` | Default: the Sun, Moon and the five classical planets. |

Both return `date` and `geo` as `/positions` does, `historic_date` and `historic_geo` in the
same form (`historic_geo` is `null` in geocentric mode), and `ps`. In topocentric mode they
add `points` and `historic_points`: the ascendant, MC and the other chart angles at the
target and at the historic moment and place, as in `/angles`.

Each body is keyed `tp:` and its source (`tp:su`), with the plain key in `source`.

`/transposed-positions` gives each point in all three coordinate systems, with the fields of
`/extended-positions`. `lng` and `lat` are the historic values; `ras` and `dcl` use the
obliquity of the date; `azi` and `alt` are for the target place and moment. Only `azi_speed`
and `alt_speed` are not zero, since the point turns with the sky and has no motion of its
own. `dist` is the body's distance at the historic moment.

`/transposed-transits` gives the same days and fields as `/rise-sets`, with each point's
`lng` and `lat`, but `days` defaults to 1 and `pdays` to 0. A fixed point has no disc and
no parallax, so of the rise/set options only `horizon`, `refraction` (with `pressure` and
`temp`), `dip` and `nolat` have an effect; `horizon_alt` in the response is the resulting
altitude at rising and setting.

```json
{ "key": "tp:su", "source": "su", "lng": 93.5725, "lat": 0.0001, "days": [ { "day_start": 2461366.5099, "rise": 2461366.8383, "mc": 2461367.0003,
  "set": 2461367.1620, "ic": 2461367.5004, "alt_min": -54.2375, "alt_max": 13.7482 }, … ] }
```

`/longitude` and `/longitudes` return nothing but longitudes and cost about half as much
as full positions. Naming an ayanamsha in `aya` makes them sidereal directly; `sid` is not
needed there.

## Bulk endpoints

For large sets of records the bulk endpoints take a `POST` with the records as JSON
(`content-type: application/json`). The options go in the query string, with the same
parameters as the `GET` endpoints. They are generic: the service calculates and filters by
position, and hands back each record's own `ref` and `tags` untouched, so anything specific
to an application stays in the client.

| Endpoint | Body | Returns |
|---|---|---|
| `POST /bulk/charts` | a list of records | the positions of `bodies` for each record |
| `POST /bulk/aspects/pairs` | a list of pairs | the pairs in aspect |
| `POST /bulk/aspects/one-to-many` | a source record and a list of targets | the targets in aspect to the source |
| `POST /bulk/aspects/many-to-many` | a list of records | every two records in aspect |

### The record

```json
{
  "ref": "UniqueNameA",
  "lat": 44.8993,
  "lng": 12.39373,
  "alt": 0,
  "dt": "1976-12-08T17:39:45Z",
  "tags": { "sex": "f" }
}
```

| Field | Type | Required | Meaning |
|---|---|---|---|
| `ref` | string | yes | The client's identifier, returned with every result. Not checked for uniqueness |
| `lat`, `lng` | number | yes | Latitude (−90 to 90, north positive) and longitude (−180 to 180, east positive) in degrees |
| `alt` | number | no | Altitude in metres. Default 0 |
| `dt` | string | one of `dt`, `jd` | Date-time, `YYYY-MM-DDThh:mm:ss`, with or without a final `Z`: UTC unless `tzo` is given. Years before 1000 are accepted in the proleptic Gregorian calendar with astronomical years, negative ones included: `0900-07-06T09:24:37`, `-0043-03-15` (44 BC) |
| `tzo` | integer | no | Seconds `dt` is ahead of UTC: `3600` for +01:00, `-18000` for −05:00, `19800` for +05:30. Any whole number of seconds within a day, so local solar time can be given. Returned with the record. Ignored with `jd` |
| `jd` | number | one of `dt`, `jd` | Julian Day (UT). Takes precedence over `dt` |
| `tags` | any JSON | no | Returned with every result. If it is an object, its members can be used by the `tags` filter; a member may be a list |

Records need not be sorted by date. Other fields are ignored.

### Request bodies

A list of records, for `/bulk/charts` and `/bulk/aspects/many-to-many`, sent either bare or
under `items`:

```json
[
  { "ref": "UniqueNameA", "lat": 44.8993, "lng": 12.39373, "dt": "1976-12-08T17:39:45Z", "tags": { "sex": "f" } },
  { "ref": "UniqueNameB", "lat": 48.1462, "lng": 11.38975, "dt": "1969-07-06T09:24:37Z" }
]
```

```json
{ "items": [ { "ref": "UniqueNameA", "lat": 44.8993, "lng": 12.39373, "jd": 2443121.2359375 } ] }
```

Pairs, for `/bulk/aspects/pairs` (also bare or under `items`). Aspects are sought only
between the `a` and the `b` of the same pair:

```json
[
  {
    "a": { "ref": "UniqueNameA", "lat": 62.1854, "lng": 16.6714, "dt": "1973-04-17T11:23:19Z" },
    "b": { "ref": "UniqueNameB", "lat": 44.8993, "lng": 12.39373, "dt": "1976-12-08T17:39:45Z" }
  }
]
```

One to many, for `/bulk/aspects/one-to-many` (`targets` is accepted for `target`):

```json
{
  "source": { "ref": "UniqueNameA", "lat": 62.1854, "lng": 16.6714, "dt": "1973-04-17T11:23:19Z" },
  "target": [
    { "ref": "UniqueNameB", "lat": 44.8993, "lng": 12.39373, "dt": "1976-12-08T17:39:45Z", "tags": { "sex": "f" } },
    { "ref": "UniqueNameC", "lat": 48.1462, "lng": 11.38975, "dt": "1969-07-06T09:24:37Z", "tags": { "sex": "f" } }
  ]
}
```

### Query parameters

| Parameter | Used by | Meaning |
|---|---|---|
| `bodies` | all | Bodies of the chart, or of chart A in an aspect search. Default: the default set (with the ascendant) for charts; Sun, Moon and planets for aspects |
| `bodies2` | aspects | Bodies of chart B. Default: the same as `bodies` |
| `aspects`, `orb` | aspects | As for `/aspects`: `angle:orb` pairs such as `aspects=150:2.0167`, or one `orb` for the major aspects. An aspect counts on either side of chart A |
| `tags` | charts, one-to-many, many-to-many | Keep only records whose `tags` have all these members, as `key:value` pairs: `tags=sex:f,group:2`. A tag that is a list matches if any of its members does. Applied before anything is calculated. Not applied to `source` or to pairs |
| `prog` | aspects | Compare secondary-progressed charts (a day for each year of age) as they stand on `dt`/`jd` (default now): `a`, `b` or `ab` |
| `ps` | all | `geo` (default) or `topo` |
| `aya` with `sid=1` | all | Sidereal longitudes, each chart with the ayanamsha of its own date |

In an aspect search chart A is the `a` of a pair, the `source`, or either record of a
many-to-many list; chart B is the `b`, a target, or the other record.

### Response: `/bulk/charts`

`POST /bulk/charts?bodies=as,su,mo`

```json
{
  "ps": "geocentric",
  "sidereal": null,
  "count": 1,
  "charts": [
    {
      "ref": "UniqueNameB",
      "tags": { "sex": "f" },
      "date": { "jd": 2443121.2359375 },
      "geo": { "lat": 44.8993, "lng": 12.39373, "alt": 0.0 },
      "engine": "jpl",
      "bodies": [
        { "key": "as", "dist": 0.0, "dist_speed": 0.0, "lng": 107.56774342163084, "lat": 0.0, "lng_speed": 291.814407679972, "lat_speed": 0.0 },
        { "key": "su", "dist": 0.9848618676039517, "dist_speed": -0.000122096962651419, "lng": 256.7761586614102, "lat": -0.00011947845843578805, "lng_speed": 1.015673628529612, "lat_speed": -1.4649013064418188e-05 },
        { "key": "mo", "dist": 0.0026606808365049854, "dist_speed": -1.8793591885415267e-05, "lng": 98.8716828827942, "lat": -4.704603314531093, "lng_speed": 12.3571274141554, "lat_speed": -0.446406895446394 }
      ]
    }
  ],
  "errors": []
}
```

| Field | Meaning |
|---|---|
| `ps` | The perspective used |
| `sidereal` | Key of the ayanamsha applied, or `null` for tropical longitudes |
| `count` | Number of charts returned |
| `charts` | One per record that could be calculated, in the order of the request |
| `charts[].ref`, `.tags` | As sent; `tags` is left out if none were sent |
| `charts[].date`, `.geo` | The moment and place, as in the `GET` endpoints |
| `charts[].engine` | How the positions were calculated: `jpl`, or `analytic` for the built-in series |
| `charts[].bodies` | Ecliptic positions in the order of `bodies`, as in `/positions`: degrees, degrees per day, AU. A negative `lng_speed` means retrograde |
| `errors` | Records left out; see [Errors in bulk requests](#errors-in-bulk-requests) |

### Response: aspect searches

`POST /bulk/aspects/one-to-many?bodies=su,mo,ve,ma&aspects=90:6,150:3&tags=sex:f`

```json
{
  "ps": "geocentric",
  "sidereal": null,
  "bodies": ["su", "mo", "ve", "ma"],
  "bodies2": ["su", "mo", "ve", "ma"],
  "targets": [ { "angle": 90.0, "orb": 6.0 }, { "angle": 150.0, "orb": 3.0 } ],
  "source": { "ref": "UniqueNameA", "tags": { "sex": "m" } },
  "count": 2,
  "matches": [
    {
      "ref": "UniqueNameB",
      "tags": { "sex": "f" },
      "closest": 0.23993932459211464,
      "aspects": [
        { "a": "su", "b": "ve", "lng_a": 27.309892975443553, "lng_b": 299.05427383564705, "aspect": 90.0, "orb": 6.0, "divergence": -1.7443808602034778 },
        { "a": "ve", "b": "ve", "lng_a": 29.29421316023914, "lng_b": 299.05427383564705, "aspect": 90.0, "orb": 6.0, "divergence": 0.23993932459211464 }
      ]
    },
    {
      "ref": "UniqueNameC",
      "tags": { "sex": "f" },
      "closest": 1.2149320634413243,
      "aspects": [
        { "a": "ma", "b": "su", "lng_a": 315.33643587500603, "lng_b": 104.12150381156471, "aspect": 150.0, "orb": 3.0, "divergence": -1.2149320634413243 }
      ]
    }
  ],
  "errors": []
}
```

`/bulk/aspects/pairs` and `/bulk/aspects/many-to-many` have no `source`, and each match
names both records:

```json
{
  "a": { "ref": "UniqueNameB", "tags": { "sex": "f" } },
  "b": { "ref": "UniqueNameC", "tags": { "sex": "f" } },
  "closest": 0.3898435798829496,
  "aspects": [
    { "a": "ve", "b": "ve", "lng_a": 299.05427383564705, "lng_b": 59.444117415530016, "aspect": 120.0, "orb": 6.0, "divergence": 0.3898435798829496 }
  ]
}
```

| Field | Meaning |
|---|---|
| `ps`, `sidereal` | As for charts |
| `bodies`, `bodies2` | The bodies taken from chart A and from chart B |
| `targets` | The aspects sought, each with its orb |
| `progressed` | Only with `prog`: the `date` progressed to, and whether `a` and `b` are `progressed` or `natal` |
| `source` | One-to-many only: the source's `ref` and `tags` |
| `count` | Number of matches |
| `matches` | Only the records, or pairs, with at least one aspect, in the order of the request |
| `matches[].ref`, `.tags` | One-to-many: the matching target |
| `matches[].a`, `.b` | Pairs and many-to-many: `ref` and `tags` of the records taken as chart A and chart B |
| `matches[].closest` | The smallest `divergence` among the aspects, without its sign, for ranking |
| `matches[].aspects[]` | `a`, `b`: body keys of chart A and B; `lng_a`, `lng_b`: their longitudes; `aspect`, `orb`: the target matched; `divergence`: degrees from exact, signed: the separation less the aspect, so negative when the two are closer together than the exact angle |
| `errors` | Records left out |

In a many-to-many search with the same `bodies` and `bodies2` each two records appear once,
the earlier of the list as `a`. With different lists they are tried both ways round, and
`a` is the record whose `bodies` were used.

### Errors in bulk requests

A problem with one record never fails the request. The record is left out and listed:

```json
"errors": [
  { "index": 0, "ref": "X", "error": "invalid item: invalid type: string \"north\", expected f64" },
  { "index": 1, "ref": null, "error": "invalid item: missing field `ref`" },
  { "ref": "Y", "error": "invalid location: latitude 95 out of range -90..=90" },
  { "ref": "Z", "error": "1585-07-06 (JD 2300155.501488508) is outside the JPL ephemeris data for NAIF id 399, which covers 1849-12-26 to 2150-01-22" }
]
```

An item that cannot be read at all (a missing or mistyped field) has its position in the
list as `index`, and its `ref` if one could be found. A pair is left out if either of its
records fails. The request as a whole fails, with `valid: false` and an `error` as for the
other endpoints, only when:

| Status | Cause |
|---|---|
| 400 | The body is not JSON, is not a list (or has none under `items`, or under `target`), the `source` is missing or invalid, or a query parameter is wrong |
| 413 | More than 100,000 records, more than 5,000 after filtering for a many-to-many search, or a body over 64 MB |
| 422 | The `source` chart cannot be calculated |

### Example

```bash
curl -X POST 'http://127.0.0.1:8087/bulk/aspects/one-to-many?bodies=ma&bodies2=su,mo,ve&aspects=150:2.0167&tags=sex:f' -H 'content-type: application/json' -d @records.json
```

### Spreadsheets as the source

Each bulk endpoint has a twin that takes a spreadsheet in place of the JSON list, one record
(or one pair) to a row. They take `multipart/form-data`, with the same query string as the
JSON endpoints.

| Endpoint | Rows |
|---|---|
| `POST /bulk/sheet/preview?target=…` | Reads the file and suggests a mapping; calculates nothing |
| `POST /bulk/charts/sheet` | one record each |
| `POST /bulk/aspects/pairs/sheet` | one pair each |
| `POST /bulk/aspects/one-to-many/sheet` | one target each; the source is a row or the `source` part |
| `POST /bulk/aspects/many-to-many/sheet` | one record each |

| Form part | Meaning |
|---|---|
| `file` | The spreadsheet: `.xlsx`, `.xlsm`, `.xlsb`, `.xls`, `.ods`, `.csv` or `.tsv`, up to 2 MB unless `MAX_SPREADSHEET_UPLOAD_MB` sets another limit. Its name must carry the extension |
| `mapping` | JSON saying which column feeds each field. Optional: without one, the columns are guessed from their names |
| `source` | One-to-many only: the source record as JSON, when it is not a row of the sheet |

It is meant to be used in two steps, and nothing is kept between them: the file is sent
both times.

1. **Preview.** `/bulk/sheet/preview` with `target` set to `charts`, `pairs`, `one-to-many`
   or `many-to-many` answers with the sheet's `columns` (each with a `key` and sample
   values), its first 20 `rows`, the `sheets` of a workbook, and a `mapping`: the one sent,
   or one guessed from the column names (`suggested` is then `true`). `problems` lists what
   keeps the mapping from fitting, and `items` and `errors` show the first rows as the
   records the mapping makes of them. `formats` says how each record's date and time
   columns were found to be written, judged on the first 1,000 rows: for the dates a
   `pattern` such as `d/m/Y`, its `order` and `separator`, an `example`, and whether any
   date `settled` the order; for the times a `pattern` such as `H.M` or `h:M am/pm`.
2. **Calculate.** The matching `…/sheet` endpoint, with the mapping corrected as needed.
   The reply is that of the JSON endpoint, plus `sheet`: the file's name, the `rows` read,
   how many were `used` and how many were `blank`, and the mapping applied. A row that
   cannot be read is listed under `errors` with its `row` number as the spreadsheet shows
   it; the rest are calculated. A mapping that does not fit the sheet is a 422 listing
   every problem.

A column is named by its key: the header in snake case, so "Birth Date" is `birth_date`.

```json
{
  "sheet": "People",
  "header_row": 1,
  "decimal_comma": false,
  "record": {
    "ref": "name",
    "date": "birth_date", "time": "birth_time", "offset": "tz",
    "lat": "lat", "lng": "lng",
    "tags": { "sex": "gender" }
  }
}
```

| Member | Meaning |
|---|---|
| `sheet` | The worksheet, by name or by position from 0. The first by default |
| `header_row` | The row with the column headers, counted from 1. The first by default |
| `date_order` | How `03/04/1999` is read: `dmy` or `mdy`. Left out (or `auto`), the order is worked out from the column's own dates, day first if none of them settles it. A date that starts with the year is always read as such |
| `decimal_comma` | `true` to read every comma in a number as a decimal one. Seldom needed: a decimal comma is recognised from the column's own numbers |
| `record` | The fields of each row's record. For pairs, `a` and `b` instead, each with the same fields |
| `tzo` | The offset from UTC, in seconds, of every time that has none of its own (none written after it, none in an offset column): `19800` for a sheet of times kept at +05:30. Such times are UTC without it |
| `source_row` | One-to-many: the sheet row holding the source. The first usable row by default |
| `columns` | The same mapping the other way round, column to field, in place of `record`, `a` and `b`: see below |

Since the fields are fixed and the columns are what varies, the mapping can also be given
from the sheet's side, one entry per column that is used:

```json
{
  "columns": {
    "partner_a_name": "a.name",
    "partner_a_dob": "a.dt",
    "partner_a_pob": "a.latlng",
    "partner_a_gender": "a.tags.gender",
    "partner_b_name": "b.name",
    "partner_b_dob": "b.dt",
    "partner_b_pob": "b.latlng",
    "partner_b_interests": "b.tags.interests[]"
  }
}
```

A field is one of those in the next table (`name` will do for `ref`), after `a.` or `b.` for
a pair and bare otherwise. `tags.x` makes the column tag `x`; `tags.x[]` makes it a list, the
cell parted on commas. Two columns may not feed the same field. A preview gives the mapping
in this form too: each of its `columns` has a `target`.

A date or time column can say how it is written, by giving the field as an object:

```json
{ "columns": {
    "born": { "field": "date", "format": "mdy" },
    "hour": { "field": "time", "format": "decimal" }
} }
```

| Field | `format` | Meaning |
|---|---|---|
| `date`, `dt` | `dmy`, `mdy`, `ymd` | The order of a date. One that begins with the year (three digits or more) is read as `ymd` whatever is given; the others follow this. Without it the column's own dates decide, as the preview's `formats` reports |
| `time` | `decimal` | The column holds hours as a decimal number: `17.45` is 17:27. Without it `17.45` is a time written with a dot, 17:45. The preview's `formats` marks a time column `numeric` where the question arises |

In the field-to-column form the same are a record's `date_order` and `time_format`.

The fields of a record can be spread over the columns in more than one way:

| Field | Column holds |
|---|---|
| `ref` | The record's name or id. Without one, a record is named after its row: `row-7` |
| `dt` | Date and time together: `1999-12-23 17:45`, `1999-12-23T17:45:00Z`, `23/12/1999 5:45 pm`, or a spreadsheet's date-time cell. UTC unless it ends in an offset (`+02:00`) or an offset column is mapped. Incomplete values are filled out: `1876-9-5 17` is 17:00 on 5 September |
| `date`, `time` | The date and the time of day in separate columns, joined into one moment, with `offset` or `tzo` if mapped: `25.6.1954`, `11.47` and `1` are 10:47 UT on 25 June 1954. Midnight without `time`. A time may be parted by dots (`17.45`: such a time reaches the API as a decimal, from a CSV file as from a spreadsheet, and is read as hours and minutes, so `17.3` is 17:30), may be on a twelve-hour clock (`3pm`, `5:45 PM`) and may be incomplete (`17`) |
| `jd` | A Julian Day, in place of a date. Always UT: offsets do not apply to it |
| `offset` | Hours the written time is ahead of UTC: `5.5`, `+05:30` |
| `offset_min` | The same in minutes: `330` |
| `tzo` | The same in seconds, as a record's `tzo`: `19800` |
| `lat`, `lng` | Latitude and longitude in separate columns |
| `latlng` | Both in one column: `49.38, 12.45`, or parted by a semicolon, a bar, a slash or a space. Where one of the first three parts them, commas are decimal ones: `49,38; 12,45` |
| `alt` | Altitude in metres |
| `tags` | An object of tag name to column: `{ "gender": "gender", "height": "height_range" }` puts those two columns at `tags.gender` and `tags.height`. A column whose cells hold several values is given as `{ "column": "interests", "split": "," }`, and its tag is then a list |

A record needs a moment (`dt`, `date` or `jd`) and a place (`lat` and `lng`, or `latlng`).
Times are UTC unless the cell or an offset column says otherwise; whichever way the offset is given, it comes back with the record as `tzo`, in seconds. A row with nothing in
those columns is passed over and counted as `blank`. Place names are not looked up:
coordinates are needed.

```bash
curl -F file=@sample-data/people-1000.csv 'http://127.0.0.1:8087/bulk/sheet/preview?target=charts'
curl -F file=@sample-data/people-1000.csv -F 'mapping={"columns":{"name":"ref","date":"date","time":"time","lat":"lat","lng":"lng"}}' 'http://127.0.0.1:8087/bulk/charts/sheet?bodies=su,mo'
```

`sample-data/` holds a sheet to try this with, as `people-1000.csv` and `people-1000.xlsx`:
a thousand invented people with `name`, `lat`, `lng`, a `date` written day first
(`12/9/1930`) and a `time` written with a dot (`12.47`).

## Examples

```bash
curl 'http://127.0.0.1:8087/positions?dt=1996-01-12T11:25:00&loc=56.1,-3.6&ps=topo&bodies=su,mo,ve'
```

```bash
curl 'http://127.0.0.1:8087/houses?dt=1996-01-12T16:55&tzoh=5.5&lat=28.6&lng=77.2&hsys=P,W'
```

```bash
curl 'http://127.0.0.1:8087/stations?bodies=me&num=4'
```

## Errors

Errors are JSON with `valid: false` and an `error` message. A bad parameter gives status
400, a date outside the ephemeris files 422, and an unknown path 404.

## Identifiers, not display names

Responses identify things by key or number alone: bodies (`su`), ayanamshas (`tc`), house
systems (`P`), nakshatras (`num` 1 to 27), tithis (`num`, `paksha`, `day`), karanas (`key`),
dasha systems, lots and the calculated points. Display names, their spelling, transliteration
and translation belong to the client, which can keep a dictionary by key. The one exception
is `/stars`, where the IAU name is catalogue data that a star can be looked up by.

## Using it as a library

The crate is also a library, for an application that adds access control or endpoints of its
own. The API knows nothing of users or tokens: the application wraps its routes in
middleware, and no handler changes.

```rust
use astro_calc_api::{AppState, routes};
use astro_calc_api::axum::middleware::from_fn_with_state;

let guarded = routes::calculations()
    .merge(routes::bulk())
    .merge(my_routes().with_state(my_state))
    .route_layer(from_fn_with_state(my_auth, guard));
let app = routes::serve(routes::information().merge(guarded), state);
```

| Function | Routes |
|---|---|
| `routes::information()` | `/`, `/bodies`, `/stars` |
| `routes::calculations()` | every other `GET` endpoint |
| `routes::bulk()` | every `POST` endpoint, all under `/bulk/` |
| `routes::all()` | the three together |
| `routes::serve(routes, state)` | finishes a set of routes into a service |
| `router(state)` | the whole API, open to everyone |

The guard is an ordinary Axum middleware function. This one is all an application needs;
`verify` stands for its own check of a JWT, a key or a session:

```rust
async fn guard(State(auth): State<Auth>, mut request: Request, next: Next) -> Result<Response, ApiError> {
    let caller = auth.verify(request.headers()).ok_or_else(|| ApiError::unauthorized("a valid token is required"))?;
    let is_bulk = request.extensions().get::<MatchedPath>().is_some_and(|p| p.as_str().starts_with("/bulk/"));
    if is_bulk && !caller.may_use_bulk {
        return Err(ApiError::forbidden("bulk requests are not part of this plan"));
    }
    request.extensions_mut().insert(Limits { max_records: Some(caller.max_records), ..Limits::default() });
    request.extensions_mut().insert(caller);
    Ok(next.run(request).await)
}
```

It runs before any of the request's body is read, so a refused upload costs nothing.
`Limits`, if the guard adds it, lowers the number of records, the size of a many-to-many
search or the size of a spreadsheet for that request; it cannot raise the service's own
limits. The application's handlers can take the caller as `Extension<Caller>`.

Use the `axum` the crate re-exports, or the same version of it. Each group can have a guard
of its own or be left out. `tests/access_control.rs` is a complete example.

The source is in three parts: `models` has the data types and their rules, `handlers` the
endpoints by family, and `routes` the groups above.

## Tests

```bash
cargo test
```

The tests call the router directly and need the ephemeris files in
`../astro-calc-core/data`; they are skipped if the files are absent.

## Licence

Licensed under either of the MIT licence ([LICENSE-MIT](LICENSE-MIT)) or the Apache License,
Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE)), at your option.
