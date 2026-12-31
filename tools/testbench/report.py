"""Writes the page that shows what every scene made handOs do."""

import json
import shutil
from html import escape
from pathlib import Path

HERE = Path(__file__).resolve().parent


def write(results: Path) -> Path:
    """Puts all results in the folder on one page, those of earlier runs too."""
    found = [json.loads(file.read_text()) for file in sorted(results.glob("*/result.json"))]
    for name in ("report.css", "report.js"):
        shutil.copy(HERE / name, results / name)
    page = results / "index.html"
    page.write_text(whole(found))
    return page


def whole(results: list[dict]) -> str:
    fine = sum(not faulty(result) for result in results)
    return f"""<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width">
<title>handOs test bench</title>
<link rel="icon" href="data:,">
<link rel="stylesheet" href="report.css">
<script type="module" src="report.js"></script>
</head>
<body>
<header>
<h1>handOs test bench</h1>
<p>{fine} of {len(results)} scenes went as expected. Click a time to see that moment.</p>
<nav>{"".join(link(result) for result in results)}</nav>
</header>
{"".join(section(result) for result in results)}
</body>
</html>
"""


def faulty(result: dict) -> bool:
    return any(run["faults"] for run in result["runs"])


def link(result: dict) -> str:
    return f'<a href="#{result["scene"]}" class="{state(faulty(result))}">{escape(result["title"])}</a>'


def state(bad: bool) -> str:
    return "bad" if bad else "good"


def section(result: dict) -> str:
    runs = result["runs"]
    facts = [f"your take {result['take']}" if result["take"] else "rehearsal with the choreography", result["when"]]
    if hands := result.get("hands"):
        facts.append(f"the tracker saw a hand in {hands['with_hands']} of {hands['pictures']} pictures")
    return f"""<section id="{result['scene']}">
<h2 class="{state(faulty(result))}">{escape(result['title'])}</h2>
<p>{escape(result['about'])}</p>
<p class="quiet">{escape(' · '.join(facts))}</p>
<div class="films">{"".join(film(result["scene"], run) for run in runs)}</div>
{table(runs)}
</section>
"""


def film(scene: str, run: dict) -> str:
    video = f'<video controls preload="metadata" src="{scene}/{run["video"]}"></video>' if "video" in run else ""
    log = f' · <a href="{scene}/{run["log"]}">log</a>' if "log" in run else ""
    faults = "".join(f"<li>{escape(fault)}</li>" for fault in run["faults"])
    return (f'<figure>{video}<figcaption><b class="{state(run["faults"])}">{escape(run["title"])}</b>{log}'
            f"<ul>{faults}</ul></figcaption></figure>")


def table(runs: list[dict]) -> str:
    """A line for everything that was expected, then what came unasked."""
    wanted = [[pair for pair in run["pairs"] if pair["wanted"] is not None] for run in runs]
    extra = [[pair for pair in run["pairs"] if pair["wanted"] is None] for run in runs]
    longest = max(wanted, key=len, default=[])
    if not longest:
        return ""
    heads = "".join(f"<th>{escape(run['title'])}</th>" for run in runs)
    rows = "".join(
        f"<tr><th>{escape(pair['wanted'])}</th>"
        + "".join(f"<td>{moment(cells[n]) if n < len(cells) else ''}</td>" for cells in wanted)
        + "</tr>"
        for n, pair in enumerate(longest)
    )
    more = "".join(f"<td>{' '.join(moment(pair, True) for pair in pairs) or '–'}</td>" for pairs in extra)
    return (f"<table><thead><tr><th>Expected</th>{heads}</tr></thead><tbody>{rows}"
            f"<tr class='more'><th>and also</th>{more}</tr></tbody></table>")


def moment(pair: dict, named: bool = False) -> str:
    if pair["act"] is None:
        return '<span class="bad">missing</span>'
    bad = ' class="bad"' if named and pair["counts"] else ""
    words = escape(pair["act"]) + " " if named or "*" in pair["wanted"] else ""
    # Whatever is still pressed at the end has no moment.
    time = f"{pair['t']:.1f} s" if pair["t"] < 1e6 else "at the end"
    return f'<button data-t="{min(pair["t"], 1e6)}"{bad}>{words}<small>{time}</small></button>'
