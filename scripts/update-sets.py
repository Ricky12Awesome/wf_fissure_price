"""Generate assets/sets.json from a WFCD warframe-items data/json directory."""
import json
from pathlib import Path
import sys

source = Path(sys.argv[1])
categories = {
    "Warframes": "Suits", "Sentinels": "Sentinels", "Archwing": "SpaceSuits",
    "Arch-Gun": "SpaceGuns", "Arch-Melee": "SpaceMelee", "Primary": "LongGuns",
    "Secondary": "Pistols", "Melee": "Melee",
}
equipment = {i["uniqueName"]: i for category in categories
             for i in json.loads((source / f"{category}.json").read_text())
             if i.get("name", "").endswith(" Prime") and i.get("components")}
components = {i["uniqueName"]: i["name"]
              for i in json.loads((source / "Components.json").read_text())}
sets = {}
for product, item in equipment.items():
    name = item["name"]
    parts = {}
    for ref in item["components"]:
        path = ref["uniqueName"]
        if path in equipment:  # Akimbo recipes consume two finished sidearms.
            label = equipment[path]["name"]
        elif path in components:
            label = name + " " + components[path]
        else:  # Non-relic resources such as Orokin Cells.
            continue
        part = parts.setdefault(label, dict(name=label, item=path, required=0))
        part["required"] += ref["itemCount"]
        if path.endswith("Component") and item["category"] in ("Warframes", "Archwing"):
            part["built"] = path
            part["item"] = path.removesuffix("Component") + "Blueprint"
    # The main blueprint comes first in the HUD and identifies a pending build.
    ordered = sorted(parts.values(), key=lambda p: (
        not p["name"].endswith(" Blueprint"), p["name"]))
    assert ordered[0]["name"] == name + " Blueprint"
    sets[name] = dict(product=product, section=categories[item["category"]], parts=ordered)

# The collar is a cosmetic, outside the equipment categories above.
collar = "/Lotus/Types/Recipes/Kubrow/Collars/PrimeKubrowCollarA"
sets["Kavasa Prime Kubrow Collar"] = dict(
    section="WeaponSkins", product="/Lotus/Upgrades/Skins/Kubrows/Collars/PrimeKubrowCollarA",
    parts=[dict(name="Kavasa Prime Kubrow Collar Blueprint", item=collar+"Blueprint", required=1),
           dict(name="Kavasa Prime Band", item=collar+"BandComponent", required=1),
           dict(name="Kavasa Prime Buckle", item=collar+"BuckleComponent", required=1)])
sets["Forma"] = dict(section="MiscItems", product="/Lotus/Types/Items/MiscItems/Forma",
                     parts=[dict(name="Forma Blueprint", required=1,
                                 item="/Lotus/Types/Recipes/Components/FormaBlueprint")])
out = Path(__file__).resolve().parents[1] / "assets/sets.json"
out.write_text("{\n" + ",\n".join(f'  "{name}": {json.dumps(sets[name])}'
                                  for name in sorted(sets)) + "\n}\n")
