#!/usr/bin/env python3
"""Makes src/passing.txt: people who are only there during a quest or an event, where the game's files do not say so.

    cargo run --release --example stages CACHE > stages.tsv
    python3 tools/passing.py stages.tsv src/passing.txt [folder for the downloaded pages]

The game tells when most people come and go. What is left are quests with a part of the world of their own, old
events, second copies for cutscenes, and people who come and go for a reason the game's server keeps to itself.
"""
import collections, datetime, re, sys
from places import pages

# Read one by one: those the wiki describes as there during a quest and not afterwards.
PAGES = """Arzinian Being of Bordanzan|Ethereal Man|Ethereal Lady|Ethereal Expert|Ethereal Fluke|Ethereal Guide|Ethereal Perceptive
Reginald the Gielinor Guide|Brynna the Survival Expert|Lev the Master Chef|Arthur the Quest Guide|Haluned|H.A.M. agent Sam|H.A.M. agent Michael
H.A.M. agent Charles|H.A.M. agent Christopher|H.A.M. agent Daniel|H.A.M. guard (The Chosen Commander)|H.A.M. guard (crazy)|Fisherman (Holy Grail)
Guard (King's Ransom)|Guard (Ratcatchers)|Monkey guard (Do No Evil)|Tortle (Curse of the Black Stone)|Pastkeeper (ilujanka)|Pondkeeper|Craftmaster
Mystical wisp|Khazard guard (Succession)|Torcher (Quiet Before the Swarm)|Spinner (Quiet Before the Swarm)|Splatter (Quiet Before the Swarm)
Taylor (Violet is Blue Too)""".replace("\n", "|").split("|")
# Only ever a part of people of quests, but the wiki has them there at all times: Azzanadra, a squire, My Arm, Sedridor,
# Adam, Ash, Peck, Tunks, Vannaka, Zeke, a hedgehog and Jonny the beard.
STAY = {1971, 3790, 4947, 16143, 20510, 21050, 21823, 21824, 22067, 26619, 31856, 33039}
# Names the game itself uses. Yeti Town stays after its quest.
EVENT = re.compile(r"^(QUEST_)?(XMAS|EASTER|HW|HALLOWEEN|VALENTINES|APRIL_FOOLS)_?(20)?\d\d(?!_QUEST)")
SCENE = re.compile(r"_CUTSCENE(_?\d|_|$)")


def main():
    people = collections.OrderedDict()
    for line in open(sys.argv[1]):
        i, when, name, own, forms, x, y, level = line.rstrip("\n").split("\t")
        p = people.setdefault(int(i), (when, name, own, [int(f) for f in forms.split()], []))
        p[4].append((int(x), int(y), int(level)))
    folder = sys.argv[3] if len(sys.argv) > 3 else None
    quest, during = {}, set()
    for template in ("NPC map", "LocLine"):
        for title, text in pages(template, folder).items():
            for box in re.split(r"\{\{\s*Infobox ", text)[1:]:
                field = lambda k: {m[1]: m[2] for m in re.finditer(r"^\s*\|\s*" + k + r"(\d*)\s*=[ \t]*(.*?)(?=^\s*\||^\s*\}\})", box, re.M | re.S)}
                of = field("quest")
                for v, ids in field("id").items():
                    for i in map(int, re.findall(r"\d+", ids)):
                        quest[i] = "[[" in of.get(v, of.get("", ""))
                        if title in PAGES:
                            during.add(i)
    out = {}
    for i, (when, name, own, forms, at) in people.items():
        near = lambda q: any(a[2] == b[2] and max(abs(a[0] - b[0]), abs(a[1] - b[1])) < 12 for a in at for b in q)
        # The one of a cutscene, next to the one who is always there.
        twin = SCENE.search(own) and any(k != i and p[1] == name and not SCENE.search(p[2]) and near(p[4]) for k, p in people.items())
        if when != "Quest" and (i in during or EVENT.search(own) or twin or when == "Part" and i not in STAY):
            out[i] = "q"
        elif when == "Sometimes" and not own.startswith("QUEST_"):
            known = [quest[f] for f in [i] + forms if f in quest]
            if known and not any(known):
                out[i] = "-"
    with open(sys.argv[2], "w") as f:
        f.write(f"# People who are only there during a quest or an event (q), and others who come and go but belong to the world (-),\n")
        f.write(f"# where the game's files do not say so. Made by tools/passing.py on {datetime.date.today()} with the RuneScape Wiki, CC BY-NC-SA 3.0.\n")
        for i, k in sorted(out.items()):
            f.write(f"{k}{i} {people[i][1]}\n")
    print(collections.Counter(out.values()))


main()
