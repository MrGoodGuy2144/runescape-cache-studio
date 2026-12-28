#!/usr/bin/env python3
"""Makes src/places.txt: where people, monsters and items on the ground are, from the RuneScape Wiki.

    cargo run --release --example places CACHE game.tsv
    python3 tools/places.py game.tsv src/places.txt [folder for the downloaded pages]

The wiki writes places as the map in the game shows them; the game's own list of maps tells
which part of the world that is.
"""
import collections, datetime, json, os, re, sys, time, urllib.parse, urllib.request

KINDS = {"LocLine": "npcid", "NPC map": "npcid", "ItemSpawnLine": "itemid"}


def ask(q):
    q = {**q, "format": "json", "formatversion": "2", "maxlag": "5"}
    r = urllib.request.Request("https://runescape.wiki/api.php?" + urllib.parse.urlencode(q), headers={"User-Agent": "runescape-cache-studio"})
    for i in range(5):
        try:
            d = json.load(urllib.request.urlopen(r, timeout=60))
            if "error" not in d:
                return d
        except OSError as e:
            print(e, file=sys.stderr)
        time.sleep(3 * (i + 1))
    raise SystemExit("the wiki does not answer")


def pages(template, folder):
    """Every page with this template and its text."""
    file = os.path.join(folder, template.replace(" ", "_") + ".json") if folder else None
    if file and os.path.exists(file):
        return json.load(open(file))
    out, more = {}, {}
    while True:
        d = ask({"action": "query", "generator": "embeddedin", "geititle": "Template:" + template, "geinamespace": "0", "geilimit": "50", "prop": "revisions", "rvprop": "content", "rvslots": "main", **more})
        for p in d["query"]["pages"]:
            if p.get("revisions"):
                out[p["title"]] = p["revisions"][0]["slots"]["main"]["content"]
        if "continue" not in d:
            break
        more = d["continue"]
    if file:
        json.dump(out, open(file, "w"))
    return out


def templates(text,name):
    # Templates may hold others, so brackets are counted.
    for m in re.finditer(r"\{\{\s*"+re.escape(name)+r"\s*(?=[|\n}])",text):
        d=0;i=m.start()
        while i<len(text):
            if text.startswith("{{",i): d+=1;i+=2
            elif text.startswith("}}",i):
                d-=1;i+=2
                if d==0: break
            else: i+=1
        body=text[m.end():i-2]
        # inner templates and links can hold bars
        prev=None
        while prev!=body: prev=body; body=re.sub(r"\{\{[^{}]*\}\}|\[\[[^\[\]]*\]\]|<!--.*?-->","",body,flags=re.S)
        yield [p.strip() for p in body.split("|")[1:]]
def num(s):
    m=re.fullmatch(r"\s*(-?\d+)(?:\.\d+)?\s*",s or ""); return int(m.group(1)) if m else None
def points(parts,key):
    """(id, x, y, plane, map) of one template"""
    common={};pins=[]
    for p in parts:
        m=re.match(r"\s*([A-Za-z]\w*)\s*=\s*(.*)$",p,re.S)
        if m: common[m.group(1).lower()]=m.group(2).strip(); continue
        pin={};bare=[]
        for q in p.split(","):
            m=re.match(r"\s*([A-Za-z]\w*)\s*[:=]\s*(.*)$",q,re.S)
            if m: pin[m.group(1).lower()]=m.group(2).strip()
            elif num(q) is not None: bare.append(num(q))
        if len(bare)>=2 and "x" not in pin: pin["x"],pin["y"]=str(bare[0]),str(bare[1])
        if "x" in pin and "y" in pin: pins.append(pin)
    if num(common.get("x")) is not None and num(common.get("y")) is not None: pins.append({"x":common["x"],"y":common["y"]})
    if "mapversion" in common: return
    for p in pins:
        g=lambda k,d=None: num(p.get(k)) if num(p.get(k)) is not None else (num(common.get(k)) if num(common.get(k)) is not None else d)
        ids=re.findall(r"\d+",p.get(key) or common.get(key) or "")
        x,y=g("x"),g("y")
        if x is None or y is None: continue
        yield [int(i) for i in ids],x,y,g("plane",0),g("mapid",28)


def main():
    game = collections.defaultdict(list)
    for line in open(sys.argv[1]):
        v = line.rstrip("\n").split("\t")
        game[v[0]].append(v[1:])
    folder = sys.argv[3] if len(sys.argv) > 3 else None
    areas = collections.defaultdict(list)
    for a in game["area"]:
        areas[int(a[0])].append([int(v) for v in a[1:]])
    squares = {(int(x), int(y)) for x, y in game["square"]}
    names = {k: {int(i): n for i, n in game[k]} for k in ("npc", "item")}

    def convert(x, y, level, area):
        hit = [p for p in areas.get(area, []) if p[5] <= x <= p[7] and p[6] <= y <= p[8]]
        if hit:
            p = next((p for p in hit if p[0] == level), hit[0])
            x, y = x - p[5] + p[1], y - p[6] + p[2]
        return (x, y, level) if (x // 64, y // 64) in squares and 0 <= level < 4 else None

    out, count = collections.defaultdict(set), collections.Counter()
    for template, key in KINDS.items():
        kind = key[:-2]
        for title, text in pages(template, folder).items():
            own = {int(i) for v in re.findall(r"\|\s*id\d*\s*=([\d,\s]+)", text) for i in re.findall(r"\d+", v)}
            own = [i for i in own if names[kind].get(i, "").lower() == title.split(" (")[0].lower()]
            for parts in templates(text, template):
                for ids, x, y, level, area in points(parts, key):
                    # Without a number it is the one the page is about, if there is only one.
                    ids = [i for i in ids if i in names[kind]] or (own if kind == "item" or len(own) == 1 else [])
                    at = convert(x, y, level, area)
                    count["no number" if not ids else "nowhere" if not at else "fine"] += 1
                    if at:
                        for i in ids:
                            out[kind, i].add(at)
    with open(sys.argv[2], "w") as f:
        f.write(f"# Places of people and monsters (n) and items on the ground (i), made by tools/places.py on {datetime.date.today()}\n")
        f.write("# from the RuneScape Wiki, https://runescape.wiki, CC BY-NC-SA 3.0. Number, then x,y and the floor above the ground.\n")
        for (kind, i), v in sorted(out.items()):
            f.write(f"{kind[0]}{i} " + " ".join(f"{x},{y}" + (f",{l}" if l else "") for x, y, l in sorted(v, key=lambda p: (p[2], p[0], p[1]))) + "\n")
    print(dict(count), {k: sum(q[0] == k for q in out) for k in ("npc", "item")}, sum(map(len, out.values())), "places")


if __name__ == "__main__":
    main()
