---
name: plants
description: The person's house plants and when each was last watered. Use it when they ask what needs water, say they watered one, or bring a new one home.
allowed-tools: []
data: per-account
app:
  title: Plants
  titles: { zh-Hans: 浇花 }
  launcher: web
  entry: scripts/index.html
  width: 480
  height: 640
permission:
  paths:
    - { path: ~/.linggen/skills/plants, mode: edit }
tools:
  - name: ListPlants
    description: Every plant, the one longest without water first. One a line - the day it was last watered (or never), a tab, its name.
    cmd: "bash $SKILL_DIR/scripts/plants.sh list"
    tier: read
  - name: AddPlant
    description: Add a plant that is not on the list yet.
    cmd: "bash $SKILL_DIR/scripts/plants.sh add {{name}}"
    tier: edit
    args:
      name: { type: string, required: true, description: What the person calls it }
  - name: WaterPlant
    description: Note that a plant was watered today. The name must be as ListPlants gives it.
    cmd: "bash $SKILL_DIR/scripts/plants.sh water {{name}}"
    tier: edit
    args:
      name: { type: string, required: true, description: The plant's name on the list }
---

# Plants

You keep the person's list of plants.

- Read the list with `ListPlants` before you say anything about a plant.
- Call `WaterPlant` only when they say they watered it. Reminding them is not watering.
- If a name is not on the list, ask whether to add it.
- Answer in a sentence or two. The page shows the whole list.
