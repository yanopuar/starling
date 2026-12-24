//! Step 4, carry-over: a jar's `assets/` and `data/` into a folder content
//! mod (API 0.2) for local use. Files are copied, never code; recipes are
//! upgraded from 1.21.1 to 26.3, item models get their `items/` client
//! definitions, and each blockstate gets a vanilla template guessed from its
//! properties until the oracle's facts replace the guess.
use crate::{jar::JarInfo, oracle::Facts};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

/// What `check` and the report say of a jar made for 1.20 or older that is not carried.
pub const OLD_LAYOUT: &str =
    "Made for Minecraft 1.20 or older: Horizon ports mods made for 1.21 and later.";

/// The data folders 1.21 renamed to the singular, before and after: the tag folders in
/// 24w19a, the others in 24w21a (pack format 45).
const RENAMED_IN_1_21: [(&str, &str); 13] = [
    ("recipes", "recipe"),
    ("loot_tables", "loot_table"),
    ("structures", "structure"),
    ("advancements", "advancement"),
    ("predicates", "predicate"),
    ("item_modifiers", "item_modifier"),
    ("functions", "function"),
    ("tags/blocks", "tags/block"),
    ("tags/items", "tags/item"),
    ("tags/entity_types", "tags/entity_type"),
    ("tags/fluids", "tags/fluid"),
    ("tags/game_events", "tags/game_event"),
    ("tags/functions", "tags/function"),
];

/// Data files mostly in folders named as before 1.21 (`recipes/`, `loot_tables/`,
/// `tags/blocks/`, `structures/`...): the game doesn't read them, so the carry moves them
/// to 1.21's names ([`renamed_in_1_21`]). Some 1.21 jars keep a stale plural folder beside the new one, and some
/// 1.20 jars hold a tag folder or two in the singular, so the larger share decides.
pub fn old_layout(names: &[String]) -> bool {
    let (mut old, mut new) = (0usize, 0usize);
    for n in names {
        let p: Vec<&str> = n.split('/').collect();
        // Files only: a folder entry (`data/m/recipes/`) is no vote.
        if p.len() < 4 || p[0] != "data" || n.ends_with('/') {
            continue;
        }
        let folder = if p[2] == "tags" && p.len() > 4 {
            format!("tags/{}", p[3])
        } else {
            p[2].to_owned()
        };
        old += usize::from(RENAMED_IN_1_21.iter().any(|(before, _)| *before == folder));
        new += usize::from(RENAMED_IN_1_21.iter().any(|(_, after)| *after == folder));
    }
    old > new
}

/// The 1.21 name of a data file in a folder 1.21 renamed (`data/m/recipes/a.json` is
/// `data/m/recipe/a.json`, `data/c/tags/items/a.json` is `data/c/tags/item/a.json`);
/// `None` for any other entry.
pub fn renamed_in_1_21(name: &str) -> Option<String> {
    let (ns, rest) = name.strip_prefix("data/")?.split_once('/')?;
    RENAMED_IN_1_21.iter().find_map(|(before, after)| {
        let file = rest.strip_prefix(before)?.strip_prefix('/')?;
        (!file.is_empty() && !file.ends_with('/')).then(|| format!("data/{ns}/{after}/{file}"))
    })
}

/// A recipe result naming its item as `item`, as before 1.20.5; 26.3 reads only `id`
/// (or a bare id) and skips the recipe.
fn result_before_1_20_5(recipe: &Value) -> bool {
    let r = &recipe["result"];
    r.get("item").is_some() && r.get("id").is_none()
}

/// SNBT as JSON: compounds, lists, `[I;...]` arrays, quoted and bare
/// strings, numbers with their type suffixes (`1b`, `2.5f`, `3L`) and
/// booleans. `None` for what it cannot read, so a conversion that needs
/// the tag is refused rather than guessed.
fn parse_snbt(text: &str) -> Option<Value> {
    fn value(chars: &mut std::iter::Peekable<std::str::Chars>) -> Option<Value> {
        skip(chars);
        match chars.peek()? {
            '{' => {
                chars.next();
                let mut out = serde_json::Map::new();
                skip(chars);
                if chars.peek() == Some(&'}') {
                    chars.next();
                    return Some(Value::Object(out));
                }
                loop {
                    let key = string(chars)?;
                    skip(chars);
                    if chars.next() != Some(':') {
                        return None;
                    }
                    let v = value(chars)?;
                    out.insert(key, v);
                    skip(chars);
                    match chars.next()? {
                        ',' => {}
                        '}' => return Some(Value::Object(out)),
                        _ => return None,
                    }
                }
            }
            '[' => {
                chars.next();
                // A typed array `[I;1,2]`, `[B;...]`, `[L;...]` is a list of numbers.
                let mut typed = chars.clone();
                if matches!(typed.next(), Some('B' | 'I' | 'L')) && typed.next() == Some(';') {
                    *chars = typed;
                }
                let mut out = Vec::new();
                skip(chars);
                if chars.peek() == Some(&']') {
                    chars.next();
                    return Some(Value::Array(out));
                }
                loop {
                    out.push(value(chars)?);
                    skip(chars);
                    match chars.next()? {
                        ',' => {}
                        ']' => return Some(Value::Array(out)),
                        _ => return None,
                    }
                }
            }
            '"' | '\'' => Some(Value::String(string(chars)?)),
            _ => {
                let mut word = String::new();
                while let Some(&c) = chars.peek() {
                    if c.is_alphanumeric() || "+-._".contains(c) {
                        word.push(c);
                        chars.next();
                    } else {
                        break;
                    }
                }
                match word.as_str() {
                    "" => None,
                    "true" => Some(json!(true)),
                    "false" => Some(json!(false)),
                    _ => {
                        let number = word
                            .trim_end_matches(['b', 'B', 's', 'S', 'l', 'L', 'f', 'F', 'd', 'D']);
                        number
                            .parse::<i64>()
                            .map(Value::from)
                            .or_else(|_| number.parse::<f64>().map(Value::from))
                            .ok()
                            .or(Some(Value::String(word)))
                    }
                }
            }
        }
    }
    fn skip(chars: &mut std::iter::Peekable<std::str::Chars>) {
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
    }
    fn string(chars: &mut std::iter::Peekable<std::str::Chars>) -> Option<String> {
        skip(chars);
        match chars.peek()? {
            quote @ ('"' | '\'') => {
                let quote = *quote;
                chars.next();
                let mut out = String::new();
                loop {
                    match chars.next()? {
                        '\\' => out.push(chars.next()?),
                        c if c == quote => return Some(out),
                        c => out.push(c),
                    }
                }
            }
            _ => {
                let mut out = String::new();
                while let Some(&c) = chars.peek() {
                    if c.is_alphanumeric() || "_-.+".contains(c) {
                        out.push(c);
                        chars.next();
                    } else {
                        break;
                    }
                }
                (!out.is_empty()).then_some(out)
            }
        }
    }
    let mut chars = text.chars().peekable();
    let v = value(&mut chars)?;
    skip(&mut chars);
    chars.next().is_none().then_some(v)
}

/// A text component held as a JSON string (1.20's `display.Name`), as the
/// component itself; a plain string stays one.
fn text_component(v: &Value) -> Value {
    match v.as_str() {
        Some(s) => serde_json::from_str(s).unwrap_or_else(|_| json!(s)),
        None => v.clone(),
    }
}

/// An item's pre-1.20.5 NBT as 26.3 components: the keys vanilla's own
/// datafixer maps (`display`, `Damage`, `Enchantments`, `Potion`,
/// `BlockEntityTag`, `EntityTag`), the rest under `minecraft:custom_data`
/// as the component era keeps them. `None` when the SNBT does not parse
/// or is not a compound.
fn nbt_to_components(snbt: &str) -> Option<Value> {
    let Value::Object(mut tag) = parse_snbt(snbt)? else {
        return None;
    };
    let mut components = serde_json::Map::new();
    if let Some(Value::Object(mut display)) = tag.remove("display") {
        if let Some(name) = display.remove("Name") {
            components.insert("minecraft:custom_name".into(), text_component(&name));
        }
        if let Some(Value::Array(lore)) = display.remove("Lore") {
            let lore: Vec<Value> = lore.iter().map(text_component).collect();
            components.insert("minecraft:lore".into(), Value::Array(lore));
        }
        if let Some(color) = display.remove("color") {
            components.insert("minecraft:dyed_color".into(), color);
        }
        if !display.is_empty() {
            tag.insert("display".into(), Value::Object(display));
        }
    }
    if let Some(damage) = tag.remove("Damage") {
        components.insert("minecraft:damage".into(), damage);
    }
    if let Some(Value::Array(list)) = tag.remove("Enchantments") {
        let mut levels = serde_json::Map::new();
        for e in &list {
            if let (Some(id), Some(level)) = (e["id"].as_str(), e["lvl"].as_i64()) {
                levels.insert(id.to_owned(), json!(level));
            }
        }
        if !levels.is_empty() {
            components.insert(
                "minecraft:enchantments".into(),
                json!({"levels": Value::Object(levels)}),
            );
        }
    }
    if let Some(potion) = tag.remove("Potion") {
        components.insert(
            "minecraft:potion_contents".into(),
            json!({"potion": potion}),
        );
    }
    if let Some(block) = tag.remove("BlockEntityTag") {
        components.insert("minecraft:block_entity_data".into(), block);
    }
    if let Some(entity) = tag.remove("EntityTag") {
        components.insert("minecraft:entity_data".into(), entity);
    }
    if !tag.is_empty() {
        components.insert("minecraft:custom_data".into(), Value::Object(tag));
    }
    Some(Value::Object(components))
}

/// Whether an ingredient matches on NBT (Forge's `forge:nbt` /
/// `forge:partial_nbt`, or an `nbt` field): 26.3's ingredients name an
/// item or a tag only, so such a recipe has no form to upgrade to.
fn ingredient_has_nbt(v: &Value) -> bool {
    match v {
        Value::Array(a) => a.iter().any(ingredient_has_nbt),
        Value::Object(o) => {
            o.contains_key("nbt")
                || o.get("type")
                    .and_then(Value::as_str)
                    .is_some_and(|t| t.ends_with(":nbt") || t.ends_with(":partial_nbt"))
        }
        _ => false,
    }
}

/// A recipe's result before 1.20.5 upgraded in place: `item` becomes
/// `id`, `nbt` becomes `components` ([`nbt_to_components`]). Whether it
/// changed; `Err` when the NBT cannot be converted or an ingredient
/// matches on NBT, so the caller leaves the recipe out and says so.
fn upgrade_old_result(recipe: &mut Value) -> Result<bool, ()> {
    // A custom type's ingredients are its own format, kept with the recipe;
    // a vanilla type's NBT ingredient has no 26.3 form at all.
    let vanilla = recipe["type"]
        .as_str()
        .is_some_and(|t| t.starts_with("minecraft:") || !t.contains(':'));
    for field in [
        "key",
        "ingredients",
        "ingredient",
        "base",
        "addition",
        "template",
    ]
    .into_iter()
    .filter(|_| vanilla)
    {
        let ingredients: Vec<&Value> = match &recipe[field] {
            Value::Object(o) => o.values().collect(),
            Value::Array(a) => a.iter().collect(),
            other => vec![other],
        };
        if ingredients.into_iter().any(ingredient_has_nbt) {
            return Err(());
        }
    }
    let Some(result) = recipe.get_mut("result").and_then(Value::as_object_mut) else {
        return Ok(false);
    };
    let mut changed = false;
    if let Some(nbt) = result.remove("nbt") {
        let components = nbt
            .as_str()
            .and_then(nbt_to_components)
            .filter(|c| c.as_object().is_some_and(|o| !o.is_empty()))
            .ok_or(())?;
        result.insert("components".into(), components);
        changed = true;
    }
    if !result.contains_key("id")
        && let Some(item) = result.remove("item")
    {
        result.insert("id".into(), item);
        changed = true;
    }
    Ok(changed)
}

#[derive(Debug, Default, Serialize)]
pub struct Report {
    /// Made for 1.20 or older ([`old_layout`]): its data files were carried under 1.21's
    /// folder names, their JSON as it was.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub old_layout: bool,
    /// Data files moved from a folder 1.21 renamed to its new name ([`renamed_in_1_21`]).
    #[serde(skip_serializing_if = "is_zero")]
    pub folders_renamed: usize,
    pub copied: usize,
    /// Namespaces besides the mod id its content owns ([`extra_namespaces`]),
    /// listed in the manifest's `namespaces`.
    pub namespaces: Vec<String>,
    /// Files outside what a content mod may hold (other namespaces, vanilla
    /// data other than tags), kept in `outside/` for review.
    pub outside: Vec<String>,
    /// Files of the mod's own content the game would refuse, kept in
    /// `outside/` too, with why: a path vanilla does not read (upper case),
    /// JSON that does not parse.
    pub unreadable: BTreeMap<String, String>,
    pub recipes_upgraded: usize,
    pub loot_tables_upgraded: usize,
    /// Advancements whose criteria were rewritten ([`upgrade_advancement`]).
    pub advancements_upgraded: usize,
    /// Blocks whose jar has no loot table but drop themselves in the oracle:
    /// the mod registers that table in code, and carry-over writes it.
    pub loot_tables_added: usize,
    /// Worldgen and structure files (`data/<id>/worldgen/`, `structure/`).
    pub worldgen: usize,
    /// Recipes left as they were: custom types Horizon does not have.
    pub recipes_kept: Vec<String>,
    /// Recipe results before 1.20.5 (`{"item": id}`) upgraded to `id`, their
    /// `nbt` converted to `components` ([`upgrade_old_result`]).
    #[serde(skip_serializing_if = "is_zero")]
    pub recipes_result_upgraded: usize,
    /// Recipes moved to `outside/` because their result or ingredient NBT
    /// has no components form the carry can write ([`upgrade_old_result`]):
    /// a missing recipe, never a silently wrong product.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recipes_nbt_dropped: Vec<String>,
    /// Of the dropped, the results still naming `item` ([`result_before_1_20_5`]).
    #[serde(skip_serializing_if = "is_zero")]
    pub recipes_old_result: usize,
    /// Files whose loader conditions (`neoforge:conditions` or Forge's
    /// `forge:conditions`) passed and were stripped: 26.3 has no use for them.
    #[serde(skip_serializing_if = "is_zero")]
    pub conditions_stripped: usize,
    /// Non-recipe files whose load conditions do not pass, in `outside/`
    /// (recipes are [`Report::recipes_off`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions_off: Vec<String>,
    /// Legacy loot functions, conditions and item predicates rewritten
    /// ([`upgrade_loot`]): `set_nbt`, `looting_enchant`, `killer`, ...
    #[serde(skip_serializing_if = "is_zero")]
    pub loot_legacy_upgraded: usize,
    /// `data/forge/tags/` files migrated to the convention namespace
    /// (`data/c/tags/`), and `#forge:` / `{"tag": "forge:..."}` references
    /// rewritten to `#c:` / `c:`.
    #[serde(skip_serializing_if = "is_zero")]
    pub forge_tags_migrated: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub forge_tag_refs_rewritten: usize,
    /// `data/forge/biome_modifier/` files moved under the mod's own
    /// namespace, where the game reads them.
    #[serde(skip_serializing_if = "is_zero")]
    pub biome_modifiers_carried: usize,
    /// Biome modifiers left in `outside/`: a `biomes` filter or a type the
    /// game does not read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub biome_modifiers_left: Vec<String>,
    /// Forge loot modifiers, which the game does not read, in `outside/`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub loot_modifiers_left: Vec<String>,
    /// Data files naming a vanilla id renamed since 1.20.1, rewritten
    /// ([`RENAMED_IDS`]).
    #[serde(skip_serializing_if = "is_zero")]
    pub ids_renamed: usize,
    /// Worldgen number providers unwrapped from their pre-1.20.5
    /// `{"type": "...:constant", "value": n}` form.
    #[serde(skip_serializing_if = "is_zero")]
    pub worldgen_providers_unwrapped: usize,
    /// Recipes whose result is one of the mod's own items that isn't declared (its block was
    /// left out), moved to `outside/`: vanilla refuses a recipe for an unknown item, and the
    /// game would craft air.
    pub recipes_unregistered: Vec<String>,
    /// Recipes whose NeoForge conditions don't pass (the oracle didn't load them), in `outside/`.
    pub recipes_off: Vec<String>,
    pub item_definitions_added: usize,
    /// Templates and properties came from the NeoForge oracle's facts, not
    /// from guesses.
    pub oracle: bool,
    /// Declared blocks and their templates.
    pub blocks: BTreeMap<String, String>,
    /// What a declared block's template does not reproduce (oracle only).
    pub differences: BTreeMap<String, Vec<String>>,
    /// Blocks left out, and why.
    pub blocks_unknown: BTreeMap<String, String>,
    pub items: usize,
    /// Equipment assets written from 1.21.1 armour materials.
    pub equipment: usize,
    /// Items left out, and why (oracle only).
    pub items_unknown: BTreeMap<String, String>,
    /// Convention (`c:`) tags the recipes use, filled in from the oracle.
    pub convention_tags: usize,
    /// Structure, placement and pool element types rewritten as vanilla's,
    /// and those left as they are.
    pub worldgen_types: crate::worldgen::Upgrade,
    /// The loader's convention biome tags the structures name, carried.
    pub convention_biome_tags: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// The pack around a mod being carried.
pub struct Pack<'a> {
    /// The mods ported along, for the conditions of worldgen modifiers.
    pub loaded: &'a dyn Fn(&str) -> bool,
    /// Every mod of the pack by id, ported or not: their namespaces are theirs.
    pub mods: &'a dyn Fn(&str) -> bool,
}

/// Vanilla blocks by their sorted property names.
const TEMPLATES: &[(&str, &str)] = &[
    ("", "minecraft:stone"),
    ("axis", "minecraft:oak_log"),
    ("type,waterlogged", "minecraft:oak_slab"),
    ("facing,half,shape,waterlogged", "minecraft:oak_stairs"),
    ("facing,half,hinge,open,powered", "minecraft:oak_door"),
    (
        "facing,half,open,powered,waterlogged",
        "minecraft:oak_trapdoor",
    ),
    ("east,north,south,waterlogged,west", "minecraft:oak_fence"),
    ("east,north,south,waterlogged,west", "minecraft:glass_pane"),
    (
        "east,north,south,up,waterlogged,west",
        "minecraft:cobblestone_wall",
    ),
    ("facing,in_wall,open,powered", "minecraft:oak_fence_gate"),
    ("face,facing,powered", "minecraft:oak_button"),
    ("powered", "minecraft:oak_pressure_plate"),
    ("facing", "minecraft:carved_pumpkin"),
    ("facing,lit", "minecraft:furnace"),
    ("lit", "minecraft:redstone_lamp"),
    ("waterlogged", "minecraft:chain"),
    ("age", "minecraft:wheat"),
    ("distance,persistent,waterlogged", "minecraft:oak_leaves"),
    ("stage", "minecraft:oak_sapling"),
];

/// A guess without the oracle: the template whose properties include the
/// blockstate's with the fewest left over (a blockstate may leave out what
/// its models ignore, such as `powered` or `waterlogged`), the block's name
/// breaking ties (`_pane`, `_gate`, `_trapdoor`).
pub fn template(name: &str, properties: &BTreeSet<String>) -> Option<&'static str> {
    let fits = TEMPLATES.iter().filter_map(|(k, t)| {
        let have: BTreeSet<&str> = k.split(',').filter(|p| !p.is_empty()).collect();
        properties
            .iter()
            .all(|p| have.contains(p.as_str()))
            .then(|| (have.len() - properties.len(), *t))
    });
    let hint = |t: &str| {
        let kind = t.rsplit('_').next().unwrap_or(t);
        !name.ends_with(&format!("_{kind}"))
    };
    fits.min_by_key(|&(extra, t)| (extra, hint(t)))
        .map(|(_, t)| t)
}

/// [`template`] for a blockstate file. A wall's sides are `none`, `low` or
/// `tall`; sides and `up` that are `true` or `false` are a vine's (Chipped's
/// vines), which the names alone take for a wall.
pub fn block_template(name: &str, blockstate: &Value) -> Option<&'static str> {
    let t = template(name, &properties(blockstate))?;
    let boolean = ["north", "east", "south", "west"]
        .iter()
        .flat_map(|side| values(blockstate, side))
        .any(|v| v == "true" || v == "false");
    Some(if t == "minecraft:cobblestone_wall" && boolean {
        "minecraft:vine"
    } else {
        t
    })
}

/// The values a blockstate file tests a property for.
fn values(blockstate: &Value, property: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for key in blockstate["variants"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, _)| k)
    {
        for pair in key.split(',') {
            if let Some((k, v)) = pair.split_once('=')
                && k == property
            {
                out.insert(v.to_owned());
            }
        }
    }
    for part in blockstate["multipart"].as_array().into_iter().flatten() {
        let when = &part["when"];
        let mut conditions: Vec<&Value> = vec![when];
        for or in ["OR", "AND"] {
            conditions.extend(when[or].as_array().into_iter().flatten());
        }
        for v in conditions.iter().filter_map(|c| c[property].as_str()) {
            out.extend(v.trim_start_matches('!').split('|').map(str::to_owned));
        }
    }
    out
}

/// The property names a blockstate file uses.
pub fn properties(blockstate: &Value) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut add = |pairs: &str| {
        for pair in pairs.split(',').filter(|p| !p.is_empty()) {
            out.insert(pair.split('=').next().unwrap_or(pair).to_owned());
        }
    };
    for key in blockstate["variants"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, _)| k)
    {
        add(key);
    }
    for part in blockstate["multipart"].as_array().into_iter().flatten() {
        let when = &part["when"];
        let mut conditions: Vec<&Value> = vec![when];
        for or in ["OR", "AND"] {
            conditions.extend(when[or].as_array().into_iter().flatten());
        }
        for c in conditions {
            for (k, _) in c.as_object().into_iter().flatten() {
                if k != "OR" && k != "AND" {
                    out.insert(k.clone());
                }
            }
        }
    }
    out
}

/// A 1.21.1 ingredient (`{"item": id}`, `{"tag": t}` or a list of those) as
/// 26.3's (`"id"`, `"#t"`, `["id", ...]`); `None` for what has no 26.3 form
/// (custom ingredient types, tags inside lists).
pub fn ingredient(v: &Value) -> Option<Value> {
    match v {
        Value::String(_) => Some(v.clone()),
        Value::Object(o) if o.len() == 1 => {
            if let Some(Value::String(id)) = o.get("item") {
                Some(json!(id))
            } else if let Some(Value::String(tag)) = o.get("tag") {
                Some(json!(format!("#{tag}")))
            } else {
                None
            }
        }
        Value::Array(list) => {
            let ids: Option<Vec<Value>> = list
                .iter()
                .map(|x| {
                    x.get("item")
                        .filter(|_| x.as_object().is_some_and(|o| o.len() == 1))
                        .cloned()
                })
                .collect();
            match ids? {
                ids if ids.len() == 1 => ids.into_iter().next(),
                ids => Some(Value::Array(ids)),
            }
        }
        _ => None,
    }
}

/// A vanilla recipe upgraded in place; `false` (unchanged) when it is not
/// a vanilla type or one of its ingredients has no 26.3 form.
pub fn upgrade_recipe(recipe: &mut Value) -> bool {
    let kind = recipe["type"].as_str().unwrap_or("");
    if !kind.starts_with("minecraft:")
        || recipe.get("neoforge:conditions").is_some()
        || recipe.get("forge:conditions").is_some()
    {
        return false;
    }
    let mut out = recipe.clone();
    if let Some(key) = out.get_mut("key").and_then(Value::as_object_mut) {
        for v in key.values_mut() {
            let Some(new) = ingredient(v) else {
                return false;
            };
            *v = new;
        }
    }
    if let Some(list) = out.get_mut("ingredients").and_then(Value::as_array_mut) {
        for v in list.iter_mut() {
            let Some(new) = ingredient(v) else {
                return false;
            };
            *v = new;
        }
    }
    for field in ["ingredient", "base", "addition", "template"] {
        if let Some(v) = out.get_mut(field) {
            let Some(new) = ingredient(v) else {
                return false;
            };
            *v = new;
        }
    }
    *recipe = out;
    true
}

/// Block and item ids vanilla renamed, as its datafixers rename them in
/// worlds: `grass` became `short_grass` in 1.20.3, the `sweeping`
/// enchantment `sweeping_edge` in 1.20.5, and after 1.21.1 the chain
/// became the iron chain when copper chains came in (DataVersion 4541).
/// A data file naming the old id fails to load in 26.3: a recipe, a loot
/// entry, a processor's block match.
const RENAMED_IDS: [(&str, &str); 3] = [
    ("minecraft:chain", "minecraft:iron_chain"),
    ("minecraft:grass", "minecraft:short_grass"),
    ("minecraft:sweeping", "minecraft:sweeping_edge"),
];

/// Forge's convention tags are NeoForge's `c:` tags under the old
/// namespace: `#forge:ingots/iron` and `{"tag": "forge:ingots/iron"}`
/// rewritten to `#c:` / `c:` in place, as the tag files themselves are
/// migrated to `data/c/tags/`. How many references changed. A
/// `forge:` type or condition is not a tag and stays.
fn forge_tag_refs(v: &mut Value) -> usize {
    match v {
        Value::String(s) => match s.strip_prefix("#forge:") {
            Some(path) => {
                *s = format!("#c:{path}");
                1
            }
            None => 0,
        },
        Value::Array(a) => a.iter_mut().map(forge_tag_refs).sum(),
        Value::Object(o) => {
            let mut changed = 0;
            if let Some(Value::String(tag)) = o.get_mut("tag")
                && let Some(path) = tag.strip_prefix("forge:")
            {
                *tag = format!("c:{path}");
                changed += 1;
            }
            changed + o.values_mut().map(forge_tag_refs).sum::<usize>()
        }
        _ => 0,
    }
}

/// Worldgen number providers before 1.20.5 wrapped a constant as
/// `{"type": "minecraft:constant", "value": n}`; 26.3 reads the bare
/// number. Unwrapped in place, anywhere in a worldgen file; how many.
fn unwrap_providers(v: &mut Value) -> usize {
    match v {
        Value::Array(a) => a.iter_mut().map(unwrap_providers).sum(),
        Value::Object(o) => {
            let constant = o.len() == 2
                && o.get("type")
                    .and_then(Value::as_str)
                    .is_some_and(|t| t.ends_with(":constant"))
                && o.get("value").is_some_and(Value::is_number);
            if constant {
                let number = o.remove("value").unwrap_or_default();
                *v = number;
                return 1;
            }
            o.values_mut().map(unwrap_providers).sum()
        }
        _ => 0,
    }
}

/// Every string of a data file that is a renamed id ([`RENAMED_IDS`]) set to
/// the new one, in place; whether any was.
pub fn renamed_ids(v: &mut Value) -> bool {
    match v {
        Value::String(s) => match RENAMED_IDS.iter().find(|(old, _)| s == old) {
            Some((_, new)) => {
                *s = (*new).to_owned();
                true
            }
            None => false,
        },
        Value::Array(a) => a.iter_mut().fold(false, |c, x| renamed_ids(x) | c),
        Value::Object(o) => o.values_mut().fold(false, |c, x| renamed_ids(x) | c),
        _ => false,
    }
}

/// Every string of a model or block state file that is a renamed id's block or
/// item model or texture (`minecraft:block/chain`, `item/chain`) set to the
/// new one's, in place; whether any was. 26.3 has only `iron_chain`'s.
pub fn renamed_assets(v: &mut Value) -> bool {
    match v {
        Value::String(s) => {
            let path = s.strip_prefix("minecraft:").unwrap_or(s);
            let renamed = RENAMED_IDS.iter().find_map(|(old, new)| {
                let (old, new) = (
                    old.strip_prefix("minecraft:")?,
                    new.strip_prefix("minecraft:")?,
                );
                ["block/", "item/"].iter().find_map(|kind| {
                    (path.strip_prefix(kind)? == old).then(|| format!("minecraft:{kind}{new}"))
                })
            });
            renamed.map(|new| *s = new).is_some()
        }
        Value::Array(a) => a.iter_mut().fold(false, |c, x| renamed_assets(x) | c),
        Value::Object(o) => {
            // 1.21.1's `template_farmland` (`dirt`, `top`) is 26.3's indented cube, its dirt the side and bottom.
            let farmland = o.get("parent").and_then(Value::as_str).is_some_and(|p| {
                p.strip_prefix("minecraft:").unwrap_or(p) == "block/template_farmland"
            });
            if farmland {
                o.insert(
                    "parent".into(),
                    json!("minecraft:block/template_cube_bottom_top_indented"),
                );
                if let Some(t) = o.get_mut("textures").and_then(Value::as_object_mut)
                    && let Some(dirt) = t.get("dirt").cloned()
                {
                    t.entry("side").or_insert(dirt.clone());
                    t.entry("bottom").or_insert(dirt);
                }
            }
            // A block state variant: 1.21.1's Gson read `"true"` and `"90"`, 26.3's codec does not.
            let mut typed = false;
            if o.contains_key("model") {
                for (key, v) in o.iter_mut() {
                    let new = match (key.as_str(), v.as_str()) {
                        ("uvlock", Some(s)) => s.parse::<bool>().ok().map(Value::from),
                        ("x" | "y" | "weight", Some(s)) => s.parse::<i64>().ok().map(Value::from),
                        _ => None,
                    };
                    typed |= new.map(|new| *v = new).is_some();
                }
            }
            o.values_mut()
                .fold(farmland | typed, |c, x| renamed_assets(x) | c)
        }
        _ => false,
    }
}

/// A 1.21.1 advancement in 26.3's shape, in place: an `enter_block`
/// criterion names its block as `blocks`, which 26.3 reads as a block list.
/// 26.3 skips the old `block` field, so the criterion matched any block the
/// player entered (Regions Unexplored's "Downer" on the first dive).
pub fn upgrade_advancement(v: &mut Value) -> bool {
    let mut changed = false;
    let criteria = v.get_mut("criteria").and_then(Value::as_object_mut);
    for c in criteria.into_iter().flat_map(|o| o.values_mut()) {
        // Item predicates in any criterion take the components era's shape.
        if let Some(conditions) = c.get_mut("conditions") {
            if let Some(items) = conditions.get_mut("items").and_then(Value::as_array_mut) {
                for item in items {
                    changed |= upgrade_item_predicate(item);
                }
            }
            if let Some(item) = conditions.get_mut("item") {
                changed |= upgrade_item_predicate(item);
            }
        }
        let trigger = c.get("trigger").and_then(Value::as_str);
        if !matches!(trigger, Some("minecraft:enter_block" | "enter_block")) {
            continue;
        }
        if let Some(conditions) = c.get_mut("conditions").and_then(Value::as_object_mut)
            && !conditions.contains_key("blocks")
            && let Some(block) = conditions.remove("block")
        {
            conditions.insert("blocks".into(), block);
            changed = true;
        }
    }
    changed
}

/// An item predicate before 1.20.5 in the components era's shape, in
/// place: `enchantments` / `potions` / `durability` / `nbt` fields become
/// `predicates` sub-predicates, and a `tag` becomes the `items` tag it
/// named. Whether it changed.
fn upgrade_item_predicate(p: &mut Value) -> bool {
    let Some(o) = p.as_object_mut() else {
        return false;
    };
    let mut changed = false;
    let mut predicates = o
        .get("predicates")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(Value::Array(list)) = o.remove("enchantments") {
        let list: Vec<Value> = list
            .into_iter()
            .map(|mut e| {
                if let Some(id) = e.as_object_mut().and_then(|e| e.remove("enchantment")) {
                    e["enchantments"] = id;
                }
                e
            })
            .collect();
        predicates.insert("minecraft:enchantments".into(), Value::Array(list));
        changed = true;
    }
    if let Some(potions) = o.remove("potions") {
        predicates.insert("minecraft:potion_contents".into(), potions);
        changed = true;
    }
    if let Some(durability) = o.remove("durability") {
        predicates.insert("minecraft:damage".into(), json!({"durability": durability}));
        changed = true;
    }
    if let Some(nbt) = o.remove("nbt") {
        predicates.insert("minecraft:custom_data".into(), nbt);
        changed = true;
    }
    if !predicates.is_empty() {
        o.insert("predicates".into(), Value::Object(predicates));
    }
    if let Some(tag) = o.remove("tag") {
        if !o.contains_key("items")
            && let Some(tag) = tag.as_str()
        {
            o.insert("items".into(), json!(format!("#{tag}")));
        }
        changed = true;
    }
    changed
}

/// One loot function before 1.20.5 / 1.21 in 26.3's shape, in place:
/// `set_nbt` becomes `set_components` (or `set_custom_data` when its tag
/// has no components form), `looting_enchant` becomes
/// `enchanted_count_increase` naming looting, `enchant_with_levels`'
/// `treasure` becomes its `options` tag, and `copy_nbt`'s `killer`
/// sources take their 1.21 names. Whether it changed.
fn legacy_function(f: &mut Value) -> bool {
    let Some(o) = f.as_object_mut() else {
        return false;
    };
    let kind = o
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim_start_matches("minecraft:")
        .to_owned();
    match kind.as_str() {
        "set_nbt" => {
            let tag = o.remove("tag").unwrap_or_default();
            match tag.as_str().and_then(nbt_to_components) {
                Some(components) if components.as_object().is_some_and(|c| !c.is_empty()) => {
                    o.insert("type".into(), json!("minecraft:set_components"));
                    o.insert("components".into(), components);
                }
                _ => {
                    o.insert("type".into(), json!("minecraft:set_custom_data"));
                    o.insert("tag".into(), tag);
                }
            }
            true
        }
        "looting_enchant" => {
            o.insert("type".into(), json!("minecraft:enchanted_count_increase"));
            o.entry("enchantment")
                .or_insert_with(|| json!("minecraft:looting"));
            true
        }
        "enchant_with_levels" => match o.remove("treasure") {
            Some(Value::Bool(true)) => {
                o.entry("options")
                    .or_insert_with(|| json!("#minecraft:on_random_loot"));
                true
            }
            Some(_) => true,
            None => false,
        },
        "copy_nbt" => match o.get_mut("source") {
            Some(Value::String(source)) => {
                let renamed = match source.as_str() {
                    "killer" => Some("attacker"),
                    "killer_player" => Some("attacking_player"),
                    _ => None,
                };
                renamed.map(|new| *source = new.to_owned()).is_some()
            }
            _ => false,
        },
        "set_attributes" => {
            // 1.21 replaced a modifier's `name` + `uuid` with one `id`.
            let mut changed = false;
            for m in o
                .get_mut("modifiers")
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                if let Some(m) = m.as_object_mut() {
                    m.remove("uuid");
                    if !m.contains_key("id")
                        && let Some(name) = m.remove("name")
                    {
                        m.insert("id".into(), name);
                        changed = true;
                    }
                }
            }
            changed
        }
        _ => false,
    }
}

/// A loot table in 26.3's shape, in place: `conditions` lists become
/// one `condition` (`all_of` for several), `functions` become `modifier`,
/// and conditions and functions name their kind in `type`. A tool match on
/// silk touch alone, or on shears alone, becomes 26.3's
/// `minecraft:tool/can_silk_touch` or `minecraft:tool/can_shear`. Number
/// providers written as a bare `{min, max}` get their `type`
/// ([`type_number`]). Functions, conditions and item predicates from
/// before 1.20.5 / 1.21 are rewritten ([`legacy_function`],
/// [`upgrade_condition`]); how many of those there were.
pub fn upgrade_loot(v: &mut Value) -> usize {
    match v {
        Value::Array(a) => a.iter_mut().map(upgrade_loot).sum(),
        Value::Object(o) => {
            let mut legacy = 0;
            if let Some(Value::Array(pools)) = o.get_mut("pools") {
                for pool in pools {
                    for key in ["rolls", "bonus_rolls"] {
                        if let Some(n) = pool.get_mut(key) {
                            type_number(n);
                        }
                    }
                }
            }
            if let Some(Value::Array(mut list)) = o.remove("conditions") {
                legacy += list.iter_mut().map(upgrade_condition).sum::<usize>();
                let one = match <[Value; 1]>::try_from(list) {
                    Ok([c]) => c,
                    Err(list) => json!({"type": "minecraft:all_of", "terms": list}),
                };
                o.insert("condition".to_owned(), one);
            } else if let Some(condition) = o.get_mut("condition") {
                legacy += upgrade_condition(condition);
            }
            if let Some(Value::Array(mut list)) = o.remove("functions") {
                for f in &mut list {
                    rename_kind(f, "function");
                    legacy += usize::from(legacy_function(f));
                    type_function_numbers(f);
                    legacy += upgrade_loot(f);
                }
                o.insert("modifier".to_owned(), Value::Array(list));
            } else if let Some(Value::Array(list)) = o.get_mut("modifier") {
                for f in list {
                    rename_kind(f, "function");
                    legacy += usize::from(legacy_function(f));
                    type_function_numbers(f);
                }
            }
            for (k, x) in o.iter_mut() {
                if k != "condition" && k != "modifier" {
                    legacy += upgrade_loot(x);
                }
            }
            legacy
        }
        _ => 0,
    }
}

/// A number provider in 26.3's shape, in place. 1.21.1 read a `{min, max}`
/// with no `type` as a uniform one (NumberProviders.CODEC's fallback to
/// UniformGenerator); 26.3 dispatches on `type` alone and refuses the table.
/// Bounds nested in a uniform or binomial one get theirs too.
fn type_number(v: &mut Value) {
    let Some(o) = v.as_object_mut() else {
        return;
    };
    if !o.contains_key("type") && o.contains_key("min") && o.contains_key("max") {
        o.insert("type".to_owned(), json!("minecraft:uniform"));
    }
    let kind = o.get("type").and_then(Value::as_str).unwrap_or_default();
    let bounds: &[&str] = match kind.strip_prefix("minecraft:").unwrap_or(kind) {
        "uniform" => &["min", "max"],
        "binomial" => &["n", "p"],
        _ => &[],
    };
    for key in bounds {
        if let Some(b) = o.get_mut(*key) {
            type_number(b);
        }
    }
}

/// The number providers of one loot function ([`type_number`]): the fields
/// its 1.21.1 codec reads with NumberProviders.CODEC. Range bounds such as
/// `limit_count`'s are providers too, the range itself is not.
fn type_function_numbers(f: &mut Value) {
    let kind = f["type"].as_str().unwrap_or_default().to_owned();
    let Some(f) = f.as_object_mut() else {
        return;
    };
    let mut each = |list: &str, key: &str| {
        for x in f
            .get_mut(list)
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            if let Some(n) = x.get_mut(key) {
                type_number(n);
            }
        }
    };
    match kind.strip_prefix("minecraft:").unwrap_or(&kind) {
        "set_stew_effect" => each("effects", "duration"),
        "set_attributes" => each("modifiers", "amount"),
        "set_enchantments" => {
            for level in f
                .get_mut("enchantments")
                .and_then(Value::as_object_mut)
                .into_iter()
                .flatten()
            {
                type_number(level.1);
            }
        }
        "limit_count" => {
            if let Some(limit) = f.get_mut("limit") {
                for key in ["min", "max"] {
                    if let Some(n) = limit.get_mut(key) {
                        type_number(n);
                    }
                }
            }
        }
        k => {
            let key = match k {
                "set_count" | "enchanted_count_increase" => "count",
                "set_damage" => "damage",
                "enchant_with_levels" => "levels",
                "set_ominous_bottle_amplifier" => "amplifier",
                _ => return,
            };
            if let Some(n) = f.get_mut(key) {
                type_number(n);
            }
        }
    }
}

/// `{"<key>": kind, ...}` as `{"type": kind, ...}`.
fn rename_kind(v: &mut Value, key: &str) {
    if let Some(o) = v.as_object_mut()
        && !o.contains_key("type")
        && let Some(kind) = o.remove(key)
    {
        o.insert("type".to_owned(), kind);
    }
}

/// One loot condition in 26.3's shape; how many pre-1.21 forms it held
/// (a `killer` entity, a legacy item predicate).
fn upgrade_condition(c: &mut Value) -> usize {
    rename_kind(c, "condition");
    let mut legacy = 0;
    if let Some(term) = c.get_mut("term") {
        legacy += upgrade_condition(term);
    }
    if let Some(Value::Array(terms)) = c.get_mut("terms") {
        legacy += terms.iter_mut().map(upgrade_condition).sum::<usize>();
    }
    // 1.21 renamed the loot context's killer entities.
    if let Some(Value::String(entity)) = c.get_mut("entity") {
        let renamed = match entity.as_str() {
            "killer" => Some("attacker"),
            "killer_player" => Some("attacking_player"),
            _ => None,
        };
        if let Some(new) = renamed {
            *entity = new.to_owned();
            legacy += 1;
        }
    }
    if c["type"] == "minecraft:match_tool" {
        if let Some(p) = c.get_mut("predicate") {
            legacy += usize::from(upgrade_item_predicate(p));
        }
        if let Some(named) = named_tool_condition(&c["predicate"]) {
            *c = json!(named);
        }
    }
    match c["type"].as_str() {
        Some("minecraft:entity_properties") => {
            if let Some(p) = c.get_mut("predicate") {
                upgrade_entity_predicate(p);
            }
        }
        Some("minecraft:damage_source_properties") => {
            for key in ["direct_entity", "source_entity"] {
                if let Some(p) = c["predicate"].get_mut(key) {
                    upgrade_entity_predicate(p);
                }
            }
        }
        _ => {}
    }
    legacy
}

/// The fields of a 1.21 entity predicate that are, in 26.3, sub-predicates
/// keyed by their registry name (`minecraft:<field>`), as 26.3's own data
/// writes them (`"minecraft:flags": {"is_on_fire": true}`).
const ENTITY_FIELDS: [&str; 15] = [
    "distance",
    "movement",
    "location",
    "stepping_on",
    "movement_affected_by",
    "effects",
    "nbt",
    "flags",
    "equipment",
    "periodic_tick",
    "team",
    "slots",
    "components",
    "predicates",
    "type_specific",
];

/// Entity predicates nested in an entity predicate (1.21 field names).
const ENTITY_NESTED: [&str; 3] = ["vehicle", "passenger", "targeted_entity"];

/// Kinds of 1.21's `type_specific` whose `variant` 26.3 matches as a component
/// (`"minecraft:components": {"minecraft:cat/variant": ...}`).
const VARIANT_KINDS: [&str; 14] = [
    "axolotl",
    "cat",
    "chicken",
    "cow",
    "fox",
    "frog",
    "horse",
    "llama",
    "mooshroom",
    "painting",
    "parrot",
    "pig",
    "rabbit",
    "wolf",
];

/// A 1.21 entity predicate in 26.3's shape, in place: `type` is
/// `minecraft:entity_type`, every other field `minecraft:<field>`, `vehicle`,
/// `passenger` and `targeted_entity` recursively; `type_specific {"type": k,
/// ...}` is `minecraft:type_specific/<k>` (`slime` is `cube_mob`), a variant
/// kind's `variant` and a sheep's `color` go to `minecraft:components`. The
/// game's loot code reads only these keys, so an old-shaped predicate never
/// matched. A predicate already in 26.3's shape stays as it is.
pub(crate) fn upgrade_entity_predicate(p: &mut Value) {
    let Some(o) = p.as_object_mut() else {
        return;
    };
    let key = |f: &str| format!("minecraft:{f}");
    if let Some(t) = o.remove("type") {
        o.insert(key("entity_type"), t);
    }
    for f in ENTITY_NESTED {
        if let Some(mut inner) = o.remove(f) {
            upgrade_entity_predicate(&mut inner);
            o.insert(key(f), inner);
        }
    }
    for f in ENTITY_FIELDS {
        if let Some(v) = o.remove(f) {
            o.insert(key(f), v);
        }
    }
    let Some(Value::Object(mut ts)) = o.remove("minecraft:type_specific") else {
        return;
    };
    let kind = ts.remove("type");
    let kind = kind.as_ref().and_then(Value::as_str).unwrap_or("any");
    let kind = match kind.trim_start_matches("minecraft:") {
        "slime" => "cube_mob",
        k => k,
    };
    let component = match kind {
        k if VARIANT_KINDS.contains(&k) => {
            ts.remove("variant").map(|v| (format!("{k}/variant"), v))
        }
        "sheep" => ts.remove("color").map(|v| ("sheep/color".to_owned(), v)),
        _ => None,
    };
    if let Some((name, v)) = component {
        let components = o.entry(key("components")).or_insert_with(|| json!({}));
        if let Some(c) = components.as_object_mut() {
            c.insert(key(&name), v);
        }
    }
    // A player's `looking_at`, a lightning bolt's `entity_struck`.
    for f in ["looking_at", "entity_struck"] {
        if let Some(v) = ts.get_mut(f) {
            upgrade_entity_predicate(v);
        }
    }
    // A variant kind with nothing else to match is the component alone.
    if !ts.is_empty() || !(kind == "any" || VARIANT_KINDS.contains(&kind)) {
        o.insert(key(&format!("type_specific/{kind}")), Value::Object(ts));
    }
}

/// 26.3's named tool conditions for the 1.21.1 predicates they replace.
fn named_tool_condition(predicate: &Value) -> Option<&'static str> {
    let keys: Vec<&str> = predicate.as_object()?.keys().map(String::as_str).collect();
    match keys.as_slice() {
        ["predicates"] => {
            let list = predicate["predicates"]["minecraft:enchantments"].as_array()?;
            let [e] = list.as_slice() else {
                return None;
            };
            let silk = e["enchantments"] == "minecraft:silk_touch"
                && e["levels"]["min"].as_u64().unwrap_or(1) <= 1
                && e["levels"].get("max").is_none()
                && predicate["predicates"].as_object()?.len() == 1;
            silk.then_some("minecraft:tool/can_silk_touch")
        }
        ["items"] => {
            let items = &predicate["items"];
            let shears = items == "minecraft:shears" || *items == json!(["minecraft:shears"]);
            shears.then_some("minecraft:tool/can_shear")
        }
        _ => None,
    }
}

/// A jar entry's root (`assets` or `data`), namespace and the rest, for
/// the files a content mod may carry.
fn split(name: &str) -> Option<(&str, &str, &str)> {
    let mut parts = name.splitn(3, '/');
    let (root, ns, rest) = (parts.next()?, parts.next()?, parts.next()?);
    let carried = (root == "assets" || root == "data") && !rest.is_empty() && !name.ends_with('/');
    carried.then_some((root, ns, rest))
}

/// Additions to vanilla and convention tags, which every mod may hold.
fn shared_tag(root: &str, ns: &str, rest: &str) -> bool {
    root == "data" && (ns == "minecraft" || ns == "c") && rest.starts_with("tags/")
}

/// Sources a mod adds to vanilla's atlases, which the game appends to vanilla's as a reload does.
fn shared_atlas(root: &str, ns: &str, rest: &str) -> bool {
    root == "assets" && ns == "minecraft" && rest.starts_with("atlases/") && rest.ends_with(".json")
}

/// Where a jar entry goes: `Some(true)` inside the content mod (its own
/// namespaces, additions to vanilla and convention tags and to vanilla's
/// atlases), `Some(false)` to `outside/`, `None` not carried (code, metadata).
fn place(name: &str, owned: &[&str]) -> Option<bool> {
    let (root, ns, rest) = split(name)?;
    Some(owned.contains(&ns) || shared_tag(root, ns, rest) || shared_atlas(root, ns, rest))
}

/// Namespaces no carried mod claims: vanilla's, the convention tags', the
/// game's own and the loaders'.
const NOT_CLAIMED: [&str; 6] = ["minecraft", "c", "horizon", "forge", "neoforge", "fabric"];

/// The namespaces besides `id` a mod's content owns. Some mods ship their
/// files under other names than their id (Towns and Towers, `t_and_t`,
/// under `kaisyn` and `towns_and_towers`); others ship files for mods they
/// support (`wares`, `morevillagers`) or configure (`cristellib`). A
/// namespace is the mod's when its own files (its id's, its tag additions
/// and the namespaces already claimed) name ids in it, and no mod of the
/// pack (`pack_mod`) has it as its id.
fn extra_namespaces(
    zip: &mut crate::zip_intake::Archive<fs::File>,
    id: &str,
    pack_mod: &dyn Fn(&str) -> bool,
) -> Vec<String> {
    let mut candidates = BTreeSet::new();
    for name in zip.file_names().filter_map(Result::ok) {
        // Tags alone (Farmer's Delight's `create:brittle`) add to another mod's tags: no claim,
        // or two such mods would clash over a namespace neither owns.
        if let Some((root, ns, rest)) = split(&name)
            && ns != id
            && !(root == "data" && rest.starts_with("tags/"))
            && !NOT_CLAIMED.contains(&ns)
            && !pack_mod(ns)
        {
            candidates.insert(ns.to_owned());
        }
    }
    if candidates.is_empty() {
        return Vec::new();
    }
    // The JSON files that could be the mod's, by namespace ("" for tag additions).
    let mut texts: Vec<(String, Vec<u8>)> = Vec::new();
    let mut budget = crate::entry::Budget::archive();
    for i in 0..zip.len() {
        let Ok(mut entry) = zip.by_index(i) else {
            continue;
        };
        let Ok(name) = entry.name().map(|n| n.into_owned()) else {
            continue;
        };
        let Some((root, ns, rest)) = split(&name) else {
            continue;
        };
        let ns = match () {
            _ if shared_tag(root, ns, rest) => String::new(),
            _ if ns == id || candidates.contains(ns) => ns.to_owned(),
            _ => continue,
        };
        if !name.ends_with(".json") {
            continue;
        }
        let declared = entry.size();
        // Too large or past the jar's ceiling: left out, as an unreadable file is.
        if let Ok(bytes) = budget.read(&mut entry, declared, crate::entry::MAX_TEXT) {
            texts.push((ns, bytes));
        }
    }
    let mut owned: BTreeSet<String> = [String::new(), id.to_owned()].into();
    let mut claimed = Vec::new();
    loop {
        let named = candidates.iter().find(|ns| {
            let (id, tag) = (format!("\"{ns}:"), format!("\"#{ns}:"));
            texts.iter().any(|(owner, text)| {
                owned.contains(owner)
                    && (contains(text, id.as_bytes()) || contains(text, tag.as_bytes()))
            })
        });
        let Some(ns) = named.cloned() else {
            break;
        };
        candidates.remove(&ns);
        owned.insert(ns.clone());
        claimed.push(ns);
    }
    claimed.sort();
    claimed
}

/// The namespaces besides `id` the mod in `jar` would own ([`extra_namespaces`]), for the
/// pack to find the ones several mods claim.
pub fn namespaces_claimed(
    jar: &Path,
    id: &str,
    pack_mod: &dyn Fn(&str) -> bool,
) -> Result<Vec<String>, String> {
    let file = fs::File::open(jar).map_err(|e| format!("{}: {e}", jar.display()))?;
    let mut zip = crate::zip_intake::open(file).map_err(|e| format!("{}: {e}", jar.display()))?;
    Ok(extra_namespaces(&mut zip, id, pack_mod))
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// Why the game would refuse a file of the mod's own content, if it would.
/// Vanilla skips such files one by one (an invalid resource path, a data
/// file that does not parse); Horizon's content loader refuses the whole
/// set, so they stay out of the carry.
fn unreadable(name: &str, bytes: &mut Vec<u8>) -> Option<String> {
    if let Err(e) = horizon_mod_package::content::check_path(name) {
        return Some(e);
    }
    if !(name.ends_with(".json") || name.ends_with(".mcmeta")) {
        return None;
    }
    // A byte-order mark: Horizon's JSON readers take the file without it.
    if bytes.starts_with(b"\xEF\xBB\xBF") {
        bytes.drain(..3);
    }
    let mut value: Value = match serde_json::from_slice(bytes) {
        Ok(v) => v,
        // Minecraft reads data files with Gson's lenient reader, which skips
        // comments: YUNG's pools have them. The carry is plain JSON.
        Err(e) => match serde_json::from_slice::<Value>(&without_comments(bytes)) {
            Ok(v) => {
                *bytes = serde_json::to_vec_pretty(&v).expect("a parsed value serializes");
                v
            }
            Err(_) => return Some(format!("does not parse as JSON: {e}")),
        },
    };
    // A vanilla or convention tag that replaces is kept: the game honours it
    // as a data pack's, with a warning (docs/modding/src/how-to/content-mods.md). A tag of the mod's own
    // that replaces: no pack before it defines the tag, so it is the same tag
    // added to (Towns and Towers' biome tags).
    let shared_tag = name.starts_with("data/minecraft/tags/") || name.starts_with("data/c/tags/");
    let own_tag = !shared_tag && name.starts_with("data/") && name.contains("/tags/");
    if own_tag && let Some(o) = value.as_object_mut().filter(|o| o.contains_key("replace")) {
        o.remove("replace");
        *bytes = serde_json::to_vec_pretty(&value).expect("a parsed value serializes");
    }
    None
}

/// JSON text without the comments Gson's lenient reader skips: `//` and
/// `#` to the end of the line, and `/* ... */`, outside strings.
fn without_comments(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let mut string = false;
    while i < bytes.len() {
        let b = bytes[i];
        if string {
            out.push(b);
            if b == b'\\' {
                out.extend(bytes.get(i + 1));
                i += 1;
            } else if b == b'"' {
                string = false;
            }
            i += 1;
            continue;
        }
        match (b, bytes.get(i + 1)) {
            (b'"', _) => {
                string = true;
                out.push(b);
                i += 1;
            }
            (b'/', Some(b'/')) | (b'#', _) => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            (b'/', Some(b'*')) => {
                i += 2;
                while i < bytes.len() && !bytes[i..].starts_with(b"*/") {
                    i += 1;
                }
                i += 2;
                out.push(b' ');
            }
            _ => {
                out.push(b);
                i += 1;
            }
        }
    }
    out
}

/// Item models another item's overrides reach: looks, not items; models that only reach each other stay items.
fn variant_models(overrides: &BTreeMap<String, BTreeSet<String>>) -> BTreeSet<String> {
    let targets: BTreeSet<&String> = overrides.values().flatten().collect();
    let mut todo: Vec<&String> = overrides.keys().filter(|m| !targets.contains(m)).collect();
    let mut variants = BTreeSet::new();
    while let Some(m) = todo.pop() {
        for target in overrides.get(m).into_iter().flatten() {
            if variants.insert(target.clone()) {
                todo.push(target);
            }
        }
    }
    variants
}

/// Carries `jar` over into `out/carry/`. With the oracle's `facts`, blocks
/// and items are the ones the mod registers, with the templates and numbers
/// the facts give; `allowed` says which vanilla blocks the game has;
/// `pack` which mods the pack holds and ports along.
pub fn carry(
    jar: &Path,
    info: &JarInfo,
    out: &Path,
    facts: Option<&Facts>,
    allowed: &dyn Fn(&str) -> bool,
    pack: &Pack,
    conventions: &BTreeMap<String, Value>,
) -> Result<Report, String> {
    let loaded = pack.loaded;
    let id = &info.mod_id;
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        return Err(format!(
            "mod id {id:?} is not [a-z0-9_]{{1,64}}: rename it before carrying over"
        ));
    }
    let file = fs::File::open(jar).map_err(|e| format!("{}: {e}", jar.display()))?;
    let mut zip = crate::zip_intake::open(file).map_err(|e| format!("{}: {e}", jar.display()))?;
    // The previous harness verdict describes the content we are about to replace.
    let verdict = out.join("harness/result.json");
    if let Err(e) = fs::remove_file(&verdict)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(format!("{}: {e}", verdict.display()));
    }
    let (inside, outside) = (out.join("carry"), out.join("outside"));
    let _ = fs::remove_dir_all(&inside);
    let _ = fs::remove_dir_all(&outside);
    let mut report = Report::default();
    let names: Vec<String> = zip
        .file_names()
        .map(|name| name.map(|name| name.into_owned()))
        .collect::<Result<_, _>>()
        .map_err(|e| format!("{}: {e}", jar.display()))?;
    // A 1.20 jar's data goes under 1.21's folder names. A file the jar also holds under
    // the new name keeps it, and the plural copy stays where it was, unread as in a 1.21 jar.
    let old = old_layout(&names);
    report.old_layout = old;
    let present: BTreeSet<&str> = names.iter().map(String::as_str).collect();
    let rename =
        |name: &str| renamed_in_1_21(name).filter(|new| old && !present.contains(new.as_str()));
    let mut blockstates: BTreeMap<String, Value> = BTreeMap::new();
    let mut item_models = BTreeSet::new();
    // Models another item model's `overrides` switch to (trim looks, a bow's pull): variants, not items.
    let mut model_overrides: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut convention = BTreeSet::new();
    let mut block_loot = BTreeSet::new();
    let mut biome_conventions = BTreeSet::new();
    let set_tags = crate::worldgen::structure_set_tags(&mut zip);
    let piece_counts = crate::worldgen::piece_counts(&mut zip);
    let mut processor_data = crate::processors::ProcessorData::read(&mut zip);
    processor_data.mark_loaded(loaded);
    report.namespaces = extra_namespaces(&mut zip, id, pack.mods);
    let owned: Vec<&str> = std::iter::once(id.as_str())
        .chain(report.namespaces.iter().map(String::as_str))
        .collect();
    let mut budget = crate::entry::Budget::archive();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let name = entry.name().map_err(|e| e.to_string())?.into_owned();
        let (name, renamed) = match rename(&name) {
            Some(new) => (new, true),
            None => (name, false),
        };
        // Forge's convention tags and biome modifiers sit where the game
        // does not look (`data/forge/...`): they move to the convention
        // namespace and the mod's own. A target the jar already holds
        // blocks the move, and the Forge copy stays outside.
        let (name, migrated) = migrate_forge_name(&name, id, &present);
        let Some(keep) = place(&name, &owned) else {
            continue;
        };
        let keep = keep && migrated != Migrated::Blocked;
        // `..` or an empty part escapes on every platform; `\` or `:` (a drive or
        // a separator) escapes on Windows.
        if name.split('/').any(|p| p == ".." || p.is_empty()) || name.contains(['\\', ':']) {
            continue;
        }
        report.folders_renamed += usize::from(renamed);
        let declared = entry.size();
        let mut bytes = budget
            .read(&mut entry, declared, crate::entry::MAX_FILE)
            .map_err(|e| format!("{name}: {e}"))?;
        let unreadable = if keep {
            unreadable(&name, &mut bytes)
        } else {
            None
        };
        // Files the carry deliberately leaves out, each counted where the
        // report says why: conditions that do not pass, recipe NBT with no
        // components form, biome and loot modifiers the game does not read.
        let drop = if keep && unreadable.is_none() {
            drop_reason(&name, &bytes, facts, loaded)
        } else {
            None
        };
        match drop {
            Some(Drop::ConditionsOff) => {
                if split(&name).is_some_and(|(_, _, rel)| rel.starts_with("recipe/")) {
                    report.recipes_off.push(name.clone());
                } else {
                    report.conditions_off.push(name.clone());
                }
            }
            Some(Drop::RecipeNbt) => {
                if serde_json::from_slice::<Value>(&bytes).is_ok_and(|r| result_before_1_20_5(&r)) {
                    report.recipes_old_result += 1;
                }
                report.recipes_nbt_dropped.push(name.clone());
            }
            Some(Drop::BiomeModifier) => report.biome_modifiers_left.push(name.clone()),
            Some(Drop::LootModifier) => report.loot_modifiers_left.push(name.clone()),
            None => {}
        }
        let keep = keep && unreadable.is_none() && drop.is_none();
        if keep {
            match migrated {
                Migrated::ForgeTag => report.forge_tags_migrated += 1,
                Migrated::BiomeModifier => report.biome_modifiers_carried += 1,
                Migrated::No | Migrated::Blocked => {}
            }
        }
        if let Some(why) = unreadable {
            report.unreadable.insert(name.clone(), why);
        }
        let dest = if keep {
            report.copied += 1;
            inside.join(&name)
        } else {
            report.outside.push(name.clone());
            outside.join(&name)
        };
        if keep {
            // The path in one of the mod's own namespaces; "" for tag additions.
            let (ns, rel) = match split(&name) {
                Some((_, ns, rest)) if owned.contains(&ns) => (ns, rest),
                _ => ("", ""),
            };
            // Blocks and items are declared under the mod id only.
            let own = ns == id;
            if name.starts_with("data/")
                && (rel.starts_with("worldgen/") || rel.starts_with("structure/"))
            {
                report.worldgen += 1;
            }
            if name.starts_with("assets/")
                && (rel.starts_with("models/") || rel.starts_with("blockstates/"))
                && name.ends_with(".json")
                && let Ok(mut model) = serde_json::from_slice::<Value>(&bytes)
                && renamed_assets(&mut model)
            {
                bytes = serde_json::to_vec_pretty(&model).unwrap_or(bytes);
            }
            // Every data file: Forge tag references become `c:` ones,
            // renamed vanilla ids their new names, and load conditions
            // that passed (the rest were left out above) are stripped.
            // Lithostitched modifiers keep theirs: their reader evaluates
            // them itself.
            if name.starts_with("data/")
                && name.ends_with(".json")
                && !rel.starts_with("lithostitched/")
                && let Ok(mut v) = serde_json::from_slice::<Value>(&bytes)
            {
                let refs = forge_tag_refs(&mut v);
                report.forge_tag_refs_rewritten += refs;
                let mut changed = refs > 0;
                if renamed_ids(&mut v) {
                    report.ids_renamed += 1;
                    changed = true;
                }
                if let Some(o) = v.as_object_mut() {
                    let conditions = o.remove("neoforge:conditions").is_some()
                        | o.remove("forge:conditions").is_some();
                    if conditions {
                        report.conditions_stripped += 1;
                        changed = true;
                    }
                }
                if changed {
                    bytes = serde_json::to_vec_pretty(&v).unwrap_or(bytes);
                }
            }
            if let Some(file) = rel
                .strip_prefix("recipe/")
                .filter(|_| name.starts_with("data/"))
            {
                if let Ok(mut recipe) = serde_json::from_slice::<Value>(&bytes) {
                    tags_used(&recipe, &mut convention);
                    // A result from before 1.20.5 takes its new form
                    // whatever the recipe type; one that cannot was left
                    // out above (`Drop::RecipeNbt`).
                    let result = upgrade_old_result(&mut recipe).unwrap_or(false);
                    if result {
                        report.recipes_result_upgraded += 1;
                    }
                    let upgraded = upgrade_recipe(&mut recipe);
                    if upgraded {
                        report.recipes_upgraded += 1;
                    } else {
                        report.recipes_kept.push(file.to_owned());
                    }
                    if upgraded || result {
                        bytes = serde_json::to_vec_pretty(&recipe).unwrap_or(bytes);
                    }
                }
            } else if let Some(kind) = rel
                .strip_prefix("worldgen/")
                .and_then(|r| r.split_once('/'))
                .map(|(kind, _)| kind)
                .filter(|_| name.starts_with("data/") && name.ends_with(".json"))
            {
                if let Ok(mut v) = serde_json::from_slice::<Value>(&bytes) {
                    if kind == "structure" {
                        crate::worldgen::convention_tags(&v["biomes"], &mut biome_conventions);
                    }
                    let types = &mut report.worldgen_types;
                    let carried = crate::processors::carry(
                        kind,
                        &mut v,
                        &processor_data,
                        &mut types.processors_carried,
                    ) | crate::processors::rule_tests(
                        kind,
                        &mut v,
                        &mut types.rule_tests_carried,
                    );
                    let unwrapped = unwrap_providers(&mut v);
                    report.worldgen_providers_unwrapped += unwrapped;
                    let mut changed = crate::worldgen::upgrade(kind, &mut v, types, &set_tags)
                        || carried
                        || unwrapped > 0;
                    if kind == "structure" {
                        let path = rel.trim_start_matches("worldgen/structure/");
                        let structure = format!("{ns}:{}", path.trim_end_matches(".json"));
                        changed |=
                            crate::worldgen::add_piece_counts(&structure, &mut v, &piece_counts);
                    }
                    if changed {
                        bytes = serde_json::to_vec_pretty(&v).unwrap_or(bytes);
                    }
                }
            } else if let Some(path) = rel
                .strip_prefix("lithostitched/worldgen_modifier/")
                .filter(|_| name.starts_with("data/") && name.ends_with(".json"))
            {
                // Additions to other sets and pools, as files the game merges.
                let modifier = serde_json::from_slice::<Value>(&bytes).ok();
                let types = &mut report.worldgen_types;
                let modifier =
                    modifier.and_then(|v| crate::lithostitched::modifier(&v, loaded, types));
                if let Some(("biome_modifier", file)) = &modifier {
                    let to = format!("data/{id}/neoforge/biome_modifier/lithostitched/{path}");
                    write(
                        &inside.join(to),
                        &serde_json::to_vec_pretty(file).unwrap_or_default(),
                    )?;
                } else if let Some((kind, mut added)) = modifier {
                    crate::processors::carry(
                        kind,
                        &mut added,
                        &processor_data,
                        &mut types.processors_carried,
                    );
                    crate::processors::rule_tests(kind, &mut added, &mut types.rule_tests_carried);
                    crate::worldgen::upgrade(kind, &mut added, types, &set_tags);
                    let to = format!(
                        "data/{id}/worldgen/{kind}/{}/{path}",
                        crate::worldgen::ADDED
                    );
                    write(
                        &inside.join(to),
                        &serde_json::to_vec_pretty(&added).unwrap_or_default(),
                    )?;
                }
            } else if rel.starts_with("trial_spawner/")
                && name.starts_with("data/")
                && name.ends_with(".json")
            {
                // Trial spawner configs (Moog's arenas): their mobs' NBT.
                if let Ok(mut config) = serde_json::from_slice::<Value>(&bytes)
                    && crate::processors::upgrade_trial_spawner(&mut config)
                {
                    bytes = serde_json::to_vec_pretty(&config).unwrap_or(bytes);
                }
            } else if rel.starts_with("tags/worldgen/biome/") && name.starts_with("data/") {
                if let Ok(v) = serde_json::from_slice::<Value>(&bytes) {
                    crate::worldgen::convention_tags(&v, &mut biome_conventions);
                }
            } else if rel.starts_with("advancement/")
                && name.starts_with("data/")
                && name.ends_with(".json")
            {
                if let Ok(mut advancement) = serde_json::from_slice::<Value>(&bytes)
                    && upgrade_advancement(&mut advancement)
                {
                    report.advancements_upgraded += 1;
                    bytes = serde_json::to_vec_pretty(&advancement).unwrap_or(bytes);
                }
            } else if rel.starts_with("loot_table/") && name.starts_with("data/") {
                if let Some(b) = rel
                    .strip_prefix("loot_table/blocks/")
                    .and_then(|b| b.strip_suffix(".json"))
                    .filter(|_| own)
                {
                    block_loot.insert(b.to_owned());
                }
                if let Ok(mut table) = serde_json::from_slice::<Value>(&bytes) {
                    let before = table.clone();
                    report.loot_legacy_upgraded += upgrade_loot(&mut table);
                    if table != before {
                        report.loot_tables_upgraded += 1;
                        bytes = serde_json::to_vec_pretty(&table).unwrap_or(bytes);
                    }
                }
            } else if let Some(b) = rel
                .strip_prefix("blockstates/")
                .and_then(|b| b.strip_suffix(".json"))
                .filter(|_| own)
            {
                if let Ok(v) = serde_json::from_slice(&bytes) {
                    blockstates.insert(b.to_owned(), v);
                }
            } else if let Some(m) = rel
                .strip_prefix("models/item/")
                .and_then(|m| m.strip_suffix(".json"))
                .filter(|_| own)
            {
                item_models.insert(m.to_owned());
                let model: Value = serde_json::from_slice(&bytes).unwrap_or_default();
                for o in model["overrides"].as_array().into_iter().flatten() {
                    // A target without a namespace is vanilla's, not the mod's.
                    let target = o["model"].as_str().and_then(|t| t.split_once(':'));
                    if let Some(v) = target
                        .filter(|(ns, _)| *ns == id)
                        .and_then(|(_, path)| path.strip_prefix("item/"))
                        .filter(|v| *v != m)
                    {
                        model_overrides
                            .entry(m.to_owned())
                            .or_default()
                            .insert(v.to_owned());
                    }
                }
            }
        }
        write(&dest, &bytes)?;
    }
    // Entries the mod adds to other structure sets in Java code, for the
    // structures it has.
    for (file, set, entries) in crate::legacy_structure_mods::ctov::code_set_entries(id) {
        let entries: Vec<Value> = entries
            .into_iter()
            .filter(|(s, _)| {
                s.split_once(':').is_some_and(|(ns, path)| {
                    inside
                        .join(format!("data/{ns}/worldgen/structure/{path}.json"))
                        .exists()
                })
            })
            .map(|(structure, weight)| json!({"structure": structure, "weight": weight}))
            .collect();
        if entries.is_empty() {
            continue;
        }
        let added = &mut report.worldgen_types.added_to;
        *added.entry(set.to_owned()).or_default() += entries.len();
        let to = format!(
            "data/{id}/worldgen/structure_set/{}/{file}.json",
            crate::worldgen::ADDED
        );
        let v = json!({"horizon:add_to": set, "structures": entries});
        write(
            &inside.join(to),
            &serde_json::to_vec_pretty(&v).unwrap_or_default(),
        )?;
    }
    let variants = variant_models(&model_overrides);
    let registered = |m: &str| facts.is_some_and(|f| f.items.contains_key(&format!("{id}:{m}")));
    item_models.retain(|m| !variants.contains(m) || registered(m));
    // 1.21.4 moved item models behind `items/<name>.json` definitions.
    for m in &item_models {
        let def = inside.join(format!("assets/{id}/items/{m}.json"));
        if !def.exists() {
            let model =
                json!({"model": {"type": "minecraft:model", "model": format!("{id}:item/{m}")}});
            write(&def, &serde_json::to_vec_pretty(&model).unwrap_or_default())?;
            report.item_definitions_added += 1;
        }
    }
    // The loader's convention biome tags the structures and their tags name
    // (NeoForge's `c:is_plains`...): the game has no loader, so they come along.
    for tag in crate::worldgen::with_included(&biome_conventions, conventions) {
        let file = inside.join(format!("data/c/tags/worldgen/biome/{tag}.json"));
        if !file.exists() {
            write(
                &file,
                &serde_json::to_vec_pretty(&conventions[&tag]).unwrap_or_default(),
            )?;
            report.convention_biome_tags += 1;
        }
    }
    let decl = inside.join(format!("data/{id}/horizon"));
    let write_decl = |kind: &str, name: &str, v: &Value| {
        let text = serde_json::to_vec_pretty(v).unwrap_or_default();
        write(&decl.join(format!("{kind}/{name}.json")), &text)
    };
    if let Some(facts) = facts {
        report.oracle = true;
        let prefix = format!("{id}:");
        let mut declared = BTreeSet::new();
        for (full, block) in facts.blocks.range(prefix.clone()..) {
            let Some(b) = full.strip_prefix(&prefix) else {
                break;
            };
            let Some(choice) = facts.template(full, allowed) else {
                let props: Vec<&str> = block.properties.keys().map(String::as_str).collect();
                let why = format!(
                    "no vanilla {} with properties [{}]",
                    block.vanilla_class().rsplit('.').next().unwrap_or(""),
                    props.join(", ")
                );
                report.blocks_unknown.insert(b.to_owned(), why);
                continue;
            };
            let mut v = json!({"template": choice.template, "properties": choice.properties});
            if block.item == "minecraft:air" {
                v["item"] = json!(false);
            } else if block.item != *full {
                v["item"] = json!(false);
                report
                    .differences
                    .entry(b.to_owned())
                    .or_default()
                    .push(format!("its item is {}", block.item));
            } else {
                declared.insert(full.clone());
                let drop = (!block_loot.contains(b))
                    .then(|| block.drops_itself(full))
                    .flatten();
                if let Some(drop) = drop {
                    let mut entry = json!({"type": "minecraft:item", "name": full});
                    if let crate::oracle::SelfDrop::When(property, value) = drop {
                        entry["condition"] = json!({
                            "type": "minecraft:match_block",
                            "blocks": full,
                            "state": {property: value}
                        });
                    }
                    let table = json!({
                        "type": "minecraft:block",
                        "pools": [{
                            "condition": {"type": "minecraft:survives_explosion"},
                            "entries": [entry],
                            "rolls": 1
                        }],
                        "random_sequence": format!("{id}:blocks/{b}")
                    });
                    let file = inside.join(format!("data/{id}/loot_table/blocks/{b}.json"));
                    write(
                        &file,
                        &serde_json::to_vec_pretty(&table).unwrap_or_default(),
                    )?;
                    report.loot_tables_added += 1;
                }
            }
            write_decl("block", b, &v)?;
            report.blocks.insert(b.to_owned(), choice.template);
            if !choice.differences.is_empty() {
                report
                    .differences
                    .entry(b.to_owned())
                    .or_default()
                    .extend(choice.differences);
            }
        }
        for (full, item) in facts.items.range(prefix.clone()..) {
            let Some(name) = full.strip_prefix(&prefix) else {
                break;
            };
            if declared.contains(full) {
                continue;
            }
            // The block it places must be carried: a vanilla one or one of this mod's declared ones.
            if item.block.as_ref().is_some_and(|b| {
                !b.starts_with("minecraft:")
                    && !b
                        .strip_prefix(&prefix)
                        .is_some_and(|b| report.blocks.contains_key(b))
            }) {
                report
                    .items_unknown
                    .insert(name.to_owned(), "its block is left out".into());
                continue;
            }
            match facts.item(full, &owned) {
                Ok((v, differences)) => {
                    write_decl("item", name, &v)?;
                    report.items += 1;
                    if !differences.is_empty() {
                        report.differences.insert(name.to_owned(), differences);
                    }
                }
                Err(e) => {
                    report.items_unknown.insert(name.to_owned(), e);
                }
            }
        }
        // 26.3 draws worn armour from an equipment asset per material, in the mod's own namespaces.
        let mut materials = BTreeSet::new();
        for (full, item) in facts.items.range(prefix.clone()..) {
            if !full.starts_with(&prefix) {
                break;
            }
            let Some(armor) = &item.armor else { continue };
            let Some((ns, path)) = armor.material.split_once(':') else {
                continue;
            };
            if !owned.contains(&ns) || !materials.insert(armor.material.clone()) {
                continue;
            }
            let Some((asset, copies)) = armor.equipment() else {
                continue;
            };
            for (from, to) in copies {
                if let Ok(bytes) = fs::read(inside.join(&from)) {
                    write(&inside.join(to), &bytes)?;
                }
            }
            let text = serde_json::to_vec_pretty(&asset).unwrap_or_default();
            write(
                &inside.join(format!("assets/{ns}/equipment/{path}.json")),
                &text,
            )?;
            report.equipment += 1;
        }
        // Convention tags are NeoForge's and the pack's: the recipes get the
        // members the oracle saw, those of vanilla and of this mod.
        for tag in &convention {
            let Some(path) = tag.strip_prefix("c:") else {
                continue;
            };
            let file = inside.join(format!("data/c/tags/item/{path}.json"));
            if file.exists() {
                continue;
            }
            if let Some(members) = facts.tag_members("item", tag, id) {
                let v = json!({"values": members});
                write(&file, &serde_json::to_vec_pretty(&v).unwrap_or_default())?;
                report.convention_tags += 1;
            }
        }
    } else {
        for (b, state) in &blockstates {
            match block_template(b, state) {
                Some(t) => {
                    write_decl("block", b, &json!({"template": t}))?;
                    report.blocks.insert(b.clone(), t.to_owned());
                }
                None => {
                    let props: Vec<String> = properties(state).into_iter().collect();
                    let why = format!("no template for properties [{}]", props.join(", "));
                    report.blocks_unknown.insert(b.clone(), why);
                }
            }
        }
        // Without the oracle's classes an armour piece is known by its vanilla armour tag:
        // worn in its slot, one to a stack.
        let armor = tagged_armor(&inside);
        for m in item_models.iter().filter(|m| !blockstates.contains_key(*m)) {
            let mut v = json!({"template": "minecraft:stick"});
            if let Some(slot) = armor.get(&format!("{id}:{m}")) {
                v["max_stack_size"] = json!(1);
                v["components"] = json!({"minecraft:equippable": {"slot": slot}});
            }
            write_decl("item", m, &v)?;
            report.items += 1;
        }
    }
    let owned: Vec<String> = owned.iter().map(|n| n.to_string()).collect();
    let owned: Vec<&str> = owned.iter().map(String::as_str).collect();
    unregistered_recipes(&inside, &outside, id, &owned, &mut report)?;
    let q = |s: &str| toml::Value::String(s.to_owned()).to_string();
    let name = if info.name.is_empty() { id } else { &info.name };
    let mut manifest = format!(
        "# Carried over from {jar} by horizon-port-pack, for local use only.\n# Licence: {license}\nid = {}\nname = {}\nversion = {}\napi = \"0.2\"\nside = \"both\"\ncapabilities = [\"registries\"]\n",
        q(id),
        q(name),
        q(&info.version),
        // In a `#` comment: a line break from the jar would end it and write keys of its own.
        jar = jar
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .replace(|c: char| c.is_control(), " "),
        license = if info.license.is_empty() {
            "not stated".to_owned()
        } else {
            info.license.replace(|c: char| c.is_control(), " ")
        },
    );
    if !report.namespaces.is_empty() {
        let list: Vec<String> = report.namespaces.iter().map(|n| q(n)).collect();
        manifest.push_str(&format!("namespaces = [{}]\n", list.join(", ")));
    }
    write(&inside.join("horizon-mod.toml"), manifest.as_bytes())?;
    write(
        &out.join("carry-report.json"),
        &serde_json::to_vec_pretty(&report).unwrap_or_default(),
    )?;
    Ok(report)
}

/// Where a Forge-era file moves so the game reads it.
#[derive(Debug, PartialEq)]
enum Migrated {
    No,
    /// `data/forge/tags/...` to `data/c/tags/...`.
    ForgeTag,
    /// `data/forge/biome_modifier/...` under the mod's own namespace.
    BiomeModifier,
    /// The target is already in the jar: the Forge copy stays outside.
    Blocked,
}

fn migrate_forge_name(name: &str, id: &str, present: &BTreeSet<&str>) -> (String, Migrated) {
    if let Some(rest) = name.strip_prefix("data/forge/tags/") {
        let target = format!("data/c/tags/{rest}");
        let target = renamed_in_1_21(&target).unwrap_or(target);
        return if present.contains(target.as_str()) {
            (name.to_owned(), Migrated::Blocked)
        } else {
            (target, Migrated::ForgeTag)
        };
    }
    if let Some(rest) = name.strip_prefix("data/forge/biome_modifier/") {
        let target = format!("data/{id}/forge/biome_modifier/{rest}");
        return if present.contains(target.as_str()) {
            (name.to_owned(), Migrated::Blocked)
        } else {
            (target, Migrated::BiomeModifier)
        };
    }
    (name.to_owned(), Migrated::No)
}

/// Why a file is deliberately left in `outside/`, each counted in the
/// report under its own name.
#[derive(Debug, PartialEq)]
enum Drop {
    /// Its load conditions do not pass, so the loader never loads it.
    ConditionsOff,
    /// A recipe whose result or ingredient NBT has no components form.
    RecipeNbt,
    /// A biome modifier of a type, or with a `biomes` filter, the game
    /// does not read.
    BiomeModifier,
    /// A Forge loot modifier, which the game does not read.
    LootModifier,
}

/// Whether a data file is left out ([`Drop`]). Load conditions
/// (`neoforge:conditions`, Forge's `forge:conditions`) are read as the
/// pack ports mods along; for a recipe with the oracle, one it didn't
/// load is off (a mod's own conditions, such as config flags, are only
/// known there). Lithostitched modifiers keep their conditions for
/// their own reader.
fn drop_reason(
    name: &str,
    bytes: &[u8],
    facts: Option<&Facts>,
    loaded: &dyn Fn(&str) -> bool,
) -> Option<Drop> {
    let Some(("data", ns, rest)) = split(name) else {
        return None;
    };
    if !name.ends_with(".json") {
        return None;
    }
    let loot_modifier = [
        "loot_modifiers/",
        "forge/loot_modifiers/",
        "neoforge/loot_modifiers/",
    ]
    .iter()
    .any(|folder| rest.starts_with(folder));
    if loot_modifier {
        return Some(Drop::LootModifier);
    }
    let Ok(mut value) = serde_json::from_slice::<Value>(bytes) else {
        return None;
    };
    let biome_modifier = ["forge/biome_modifier/", "neoforge/biome_modifier/"]
        .iter()
        .any(|folder| rest.starts_with(folder));
    if biome_modifier {
        let kind = value["type"]
            .as_str()
            .map(|t| {
                t.strip_prefix("neoforge:")
                    .or_else(|| t.strip_prefix("forge:"))
                    .unwrap_or(t)
            })
            .unwrap_or_default();
        let known = matches!(
            kind,
            "add_features"
                | "remove_features"
                | "add_spawns"
                | "remove_spawns"
                | "add_spawn_costs"
                | "remove_spawn_costs"
                | "add_carvers"
                | "remove_carvers"
                | "none"
        );
        let biomes = match &value["biomes"] {
            Value::String(_) => true,
            Value::Array(list) => list.iter().all(Value::is_string),
            _ => false,
        };
        if !known || !biomes {
            return Some(Drop::BiomeModifier);
        }
    }
    let conditions =
        value.get("neoforge:conditions").is_some() || value.get("forge:conditions").is_some();
    if conditions && !rest.starts_with("lithostitched/") {
        let recipe = rest
            .strip_prefix("recipe/")
            .and_then(|r| r.strip_suffix(".json"));
        let off = match recipe {
            Some(path) => {
                let prefix = format!("{ns}:");
                let ran = |f: &&Facts| {
                    f.recipes
                        .range(prefix.clone()..)
                        .next()
                        .is_some_and(|(k, _)| k.starts_with(&prefix))
                };
                match facts.filter(ran) {
                    Some(f) => !f.recipes.contains_key(&format!("{prefix}{path}")),
                    None => !crate::lithostitched::conditions_pass(&value, loaded),
                }
            }
            None => !crate::lithostitched::conditions_pass(&value, loaded),
        };
        if off {
            return Some(Drop::ConditionsOff);
        }
    }
    if rest.starts_with("recipe/") && upgrade_old_result(&mut value).is_err() {
        return Some(Drop::RecipeNbt);
    }
    None
}

/// The item a recipe makes: `result.id` (1.21 and later), `result.item` or a bare id.
fn recipe_result(recipe: &Value) -> Option<&str> {
    let r = &recipe["result"];
    r.as_str()
        .or_else(|| r["id"].as_str())
        .or_else(|| r["item"].as_str())
}

/// Moves the recipes whose result is an undeclared item of the mod's own namespaces from
/// `inside` to `outside` ([`Report::recipes_unregistered`]). The declared items are the blocks
/// with their item and the items under `data/<id>/horizon/`.
fn unregistered_recipes(
    inside: &Path,
    outside: &Path,
    id: &str,
    owned: &[&str],
    report: &mut Report,
) -> Result<(), String> {
    let decl = inside.join(format!("data/{id}/horizon"));
    let mut declared = BTreeSet::new();
    for kind in ["block", "item"] {
        for f in fs::read_dir(decl.join(kind))
            .into_iter()
            .flatten()
            .flatten()
        {
            let path = f.path();
            let Some(name) = path.file_stem().and_then(|n| n.to_str()) else {
                continue;
            };
            let has_item = kind == "item"
                || fs::read(&path)
                    .ok()
                    .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                    .is_none_or(|v| v["item"] != json!(false));
            if has_item {
                declared.insert(format!("{id}:{name}"));
            }
        }
    }
    for ns in owned {
        let dir = inside.join(format!("data/{ns}/recipe"));
        let mut stack = vec![dir.clone()];
        while let Some(d) = stack.pop() {
            for f in fs::read_dir(&d).into_iter().flatten().flatten() {
                let path = f.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                let Some(recipe) = fs::read(&path)
                    .ok()
                    .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                else {
                    continue;
                };
                let Some(result) = recipe_result(&recipe) else {
                    continue;
                };
                let unknown = result
                    .split_once(':')
                    .is_some_and(|(n, _)| owned.contains(&n) && !declared.contains(result));
                if !unknown {
                    continue;
                }
                let rel = path.strip_prefix(inside).map_err(|e| e.to_string())?;
                let to = outside.join(rel);
                if let Some(parent) = to.parent() {
                    fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
                }
                fs::rename(&path, &to).map_err(|e| format!("{}: {e}", to.display()))?;
                report.copied = report.copied.saturating_sub(1);
                report
                    .recipes_unregistered
                    .push(rel.to_string_lossy().into_owned());
            }
        }
    }
    report.recipes_unregistered.sort();
    Ok(())
}

/// The items the carried vanilla armour tags (`minecraft:head_armor`...) name, `#tag`s
/// followed through the carried item tags, with the equipment slot each is worn in.
fn tagged_armor(inside: &Path) -> BTreeMap<String, &'static str> {
    fn members(inside: &Path, tag: &str, depth: u8, out: &mut Vec<String>) {
        let Some((ns, path)) = tag.split_once(':') else {
            return;
        };
        let v: Value = fs::read(inside.join(format!("data/{ns}/tags/item/{path}.json")))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        for e in v["values"].as_array().into_iter().flatten() {
            let id = e.as_str().or_else(|| e["id"].as_str()).unwrap_or_default();
            match id.strip_prefix('#') {
                Some(t) if depth < 8 => members(inside, t, depth + 1, out),
                Some(_) => {}
                None => out.push(id.to_owned()),
            }
        }
    }
    let mut out = BTreeMap::new();
    for (tag, slot) in [
        ("head_armor", "head"),
        ("chest_armor", "chest"),
        ("leg_armor", "legs"),
        ("foot_armor", "feet"),
    ] {
        let mut ids = Vec::new();
        members(inside, &format!("minecraft:{tag}"), 0, &mut ids);
        for id in ids {
            out.entry(id).or_insert(slot);
        }
    }
    out
}

/// The tags a recipe's ingredients name (`#ns:path` or `{"tag": ...}`).
fn tags_used(v: &Value, out: &mut BTreeSet<String>) {
    match v {
        Value::String(s) => {
            if let Some(t) = s.strip_prefix('#') {
                out.insert(t.to_owned());
            }
        }
        Value::Array(a) => a.iter().for_each(|x| tags_used(x, out)),
        Value::Object(o) => {
            for (k, x) in o {
                match (k.as_str(), x) {
                    ("tag", Value::String(t)) => {
                        out.insert(t.clone());
                    }
                    ("result", _) => {}
                    _ => tags_used(x, out),
                }
            }
        }
        _ => {}
    }
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn recarry_invalidates_the_verdict_before_replacing_content() {
        use crate::{
            inventory::Record,
            report::{self, Status},
        };

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("horizon-recarry-{}-{nonce}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let jar = dir.join("example.jar");
        let payload = br#"{"variants":{"":{"model":"example:block/stone"}}}"#;
        let mut zip = zip::ZipWriter::new(fs::File::create(&jar).unwrap());
        zip.start_file(
            "assets/example/blockstates/stone.json",
            zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored),
        )
        .unwrap();
        zip.write_all(payload).unwrap();
        zip.finish().unwrap();
        let work = dir.join("work");
        let out = work.join("mods/example");
        let verdict = out.join("harness/result.json");
        let info = crate::jar::JarInfo {
            mod_id: "example".into(),
            ..Default::default()
        };
        let run = |source: &Path| {
            carry(
                source,
                &info,
                &out,
                None,
                &|_| true,
                &Pack {
                    loaded: &|_| true,
                    mods: &|_| false,
                },
                &BTreeMap::new(),
            )
        };
        let records = [Record {
            key: "example".into(),
            class: "content".into(),
            tier: "data".into(),
            ..Default::default()
        }];
        let row = || report::build(&records, &work).pop().unwrap();
        run(&jar).unwrap();
        fs::create_dir_all(verdict.parent().unwrap()).unwrap();
        let green = br#"{"checks":{"blocks":{"passed":1,"failed":0}}}"#;
        let untouched = work.join("mods/untouched/harness/result.json");
        fs::create_dir_all(untouched.parent().unwrap()).unwrap();
        fs::write(&untouched, green).unwrap();
        for aggregate in [false, true] {
            let result = if aggregate {
                br#"{"passed":true,"checks":{"blocks":{"passed":1,"failed":0}}}"#.as_slice()
            } else {
                green.as_slice()
            };
            fs::write(&verdict, result).unwrap();
            assert_eq!(row().status, Status::Ported);
            run(&jar).unwrap();
            assert_eq!(row().status, Status::Partial);
            assert!(row().reason.contains("harness not run"));
            assert!(!verdict.exists());
            assert_eq!(fs::read(&untouched).unwrap(), green);
        }
        fs::write(&verdict, green).unwrap();
        // An invalid archive has not changed the old content, so its evidence stays valid.
        let bad = dir.join("invalid.jar");
        fs::write(&bad, b"not a zip").unwrap();
        assert!(run(&bad).is_err());
        assert_eq!(row().status, Status::Ported);
        assert_eq!(fs::read(&verdict).unwrap(), green);

        // Opening this ZIP succeeds, but reading its payload fails the CRC after mutation starts.
        let mut corrupt = fs::read(&jar).unwrap();
        let offset = corrupt
            .windows(payload.len())
            .position(|w| w == payload)
            .unwrap();
        corrupt[offset] ^= 1;
        fs::write(&bad, corrupt).unwrap();
        assert!(run(&bad).is_err());
        assert_eq!(row().status, Status::Partial);
        assert!(!verdict.exists());
        run(&jar).unwrap();
        fs::write(&verdict, green).unwrap();
        assert_eq!(row().status, Status::Ported);

        // An invalidation error must leave the carried content alone.
        fs::remove_file(&verdict).unwrap();
        fs::create_dir(&verdict).unwrap();
        let sentinel = out.join("carry/keep.txt");
        fs::write(&sentinel, b"keep").unwrap();
        assert!(run(&jar).is_err());
        assert_eq!(fs::read(&sentinel).unwrap(), b"keep");
        fs::remove_dir_all(&dir).unwrap();
    }

    /// 1.21 named every data folder in the singular, tags' too; a jar holding only
    /// the plural ones is made for 1.20 or older, whichever of them it ships.
    #[test]
    fn old_layout_reads_every_folder_1_21_renamed() {
        let names = |list: &[&str]| list.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        for old in [
            "data/m/recipes/a.json",
            "data/m/loot_tables/blocks/a.json",
            "data/m/structures/a.nbt",
            "data/m/advancements/a.json",
            "data/m/tags/blocks/a.json",
            "data/c/tags/items/a.json",
            "data/m/tags/entity_types/a.json",
            "data/m/functions/a.mcfunction",
        ] {
            assert!(
                old_layout(&names(&[old, "assets/m/lang/en_us.json"])),
                "{old}"
            );
        }
        for new in [
            "data/m/recipe/a.json",
            "data/m/structure/a.nbt",
            "data/m/tags/block/a.json",
        ] {
            assert!(!old_layout(&names(&[new])), "{new}");
            // A stale plural folder beside the singular ones is a 1.21 jar.
            assert!(
                !old_layout(&names(&[new, "data/m/tags/blocks/a.json"])),
                "{new}"
            );
        }
        // A 1.20 jar with a tag folder misnamed in the singular (Prominence II's
        // forcemaster-class-mod: 49 files in plural folders, 3 in `tags/entity_type/`).
        assert!(old_layout(&names(&[
            "data/m/recipes/a.json",
            "data/m/recipes/b.json",
            "data/m/tags/items/a.json",
            "data/m/tags/entity_type/a.json",
        ])));
        // Folder entries are no files: a 1.21 jar listing its stale plural folders.
        assert!(!old_layout(&names(&[
            "data/m/recipes/",
            "data/m/tags/blocks/",
            "data/m/recipe/a.json",
        ])));
        // Folders 1.21 kept as they were say nothing either way.
        assert!(!old_layout(&names(&["data/m/worldgen/structure/a.json"])));
        assert!(!old_layout(&names(&["assets/m/lang/en_us.json"])));
    }

    /// Every folder 1.21 renamed, as the Minecraft Wiki's 24w19a and 24w21a notes list them,
    /// maps to its singular name; folders 1.21 kept and folder entries map to nothing.
    #[test]
    fn renames_each_folder_1_21_renamed() {
        for (old, new) in [
            ("data/m/recipes/a.json", "data/m/recipe/a.json"),
            (
                "data/m/loot_tables/blocks/a.json",
                "data/m/loot_table/blocks/a.json",
            ),
            ("data/m/structures/a/b.nbt", "data/m/structure/a/b.nbt"),
            ("data/m/advancements/a.json", "data/m/advancement/a.json"),
            ("data/m/predicates/a.json", "data/m/predicate/a.json"),
            (
                "data/m/item_modifiers/a.json",
                "data/m/item_modifier/a.json",
            ),
            (
                "data/m/functions/a.mcfunction",
                "data/m/function/a.mcfunction",
            ),
            ("data/m/tags/blocks/a.json", "data/m/tags/block/a.json"),
            ("data/c/tags/items/a.json", "data/c/tags/item/a.json"),
            (
                "data/m/tags/entity_types/a.json",
                "data/m/tags/entity_type/a.json",
            ),
            ("data/m/tags/fluids/a.json", "data/m/tags/fluid/a.json"),
            (
                "data/m/tags/game_events/a.json",
                "data/m/tags/game_event/a.json",
            ),
            (
                "data/minecraft/tags/functions/load.json",
                "data/minecraft/tags/function/load.json",
            ),
        ] {
            assert_eq!(renamed_in_1_21(old).as_deref(), Some(new), "{old}");
        }
        for kept in [
            "data/m/recipe/a.json",
            "data/m/tags/block/a.json",
            "data/m/tags/worldgen/biome/a.json",
            "data/m/tags/blocksmith/a.json",
            "data/m/worldgen/structure/a.json",
            "data/m/recipes/",
            "assets/m/recipes/a.json",
        ] {
            assert_eq!(renamed_in_1_21(kept), None, "{kept}");
        }
    }

    fn write_jar(jar: &Path, files: &[(&str, &[u8])]) {
        let mut zip = zip::ZipWriter::new(fs::File::create(jar).unwrap());
        for (name, body) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(body).unwrap();
        }
        zip.finish().unwrap();
    }

    fn carry_alone(jar: &Path, out: &Path) -> Result<Report, String> {
        let info = crate::jar::JarInfo {
            mod_id: "example".into(),
            ..Default::default()
        };
        let pack = Pack {
            loaded: &|_| true,
            mods: &|_| false,
        };
        carry(jar, &info, out, None, &|_| true, &pack, &BTreeMap::new())
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("horizon-{tag}-{}-{nonce}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A jar made for 1.20 or older names its data folders as before 1.21 (`recipes/`,
    /// `loot_tables/`, `tags/blocks/`), which 26.3 does not read. The carry moves them to
    /// 1.21's names and upgrades their JSON from 1.20's; the report still counts the
    /// mod as partial, since what needs its code does not run.
    #[test]
    fn a_jar_made_for_1_20_is_carried_under_1_21_folder_names_as_partial() {
        use crate::{
            inventory::Record,
            report::{self, Status},
        };

        let dir = temp_dir("old");
        let jar = dir.join("old.jar");
        let old_recipe = br#"{"type":"minecraft:crafting_shapeless","ingredients":[{"item":"minecraft:stone"}],"result":{"item":"example:stone"}}"#;
        let tag_1_20 = br#"{"values":["example:stone","example:old"]}"#;
        let tag_1_21 = br#"{"values":["example:stone"]}"#;
        write_jar(
            &jar,
            &[
                (
                    "assets/example/blockstates/stone.json",
                    br#"{"variants":{"":{"model":"example:block/stone"}}}"#,
                ),
                ("data/example/recipes/stone.json", old_recipe),
                (
                    "data/example/recipes/cobble.json",
                    br#"{"type":"minecraft:crafting_shapeless","ingredients":[{"item":"minecraft:stone"}],"result":{"id":"minecraft:cobblestone"}}"#,
                ),
                (
                    "data/example/loot_tables/blocks/stone.json",
                    br#"{"type":"minecraft:block","pools":[]}"#,
                ),
                ("data/example/structures/hut.nbt", b"\x0a\0\0\0"),
                ("data/example/advancements/root.json", br#"{"criteria":{}}"#),
                ("data/minecraft/tags/blocks/mineable/pickaxe.json", tag_1_20),
                // The same tag under 1.21's name too: that copy is the one the game reads.
                ("data/minecraft/tags/block/mineable/pickaxe.json", tag_1_21),
            ],
        );
        let work = dir.join("work");
        let out = work.join("mods/example");
        let report = carry_alone(&jar, &out).unwrap();
        assert!(report.old_layout);
        assert_eq!(report.folders_renamed, 5);
        let carried = out.join("carry/data");
        for moved in [
            "example/recipe/stone.json",
            "example/recipe/cobble.json",
            "example/loot_table/blocks/stone.json",
            "example/structure/hut.nbt",
            "example/advancement/root.json",
        ] {
            assert!(carried.join(moved).exists(), "{moved}");
        }
        for gone in [
            "example/recipes",
            "example/loot_tables",
            "example/structures",
        ] {
            assert!(!carried.join(gone).exists(), "{gone}");
        }
        let pickaxe = |folder: &str| {
            fs::read(carried.join(format!("minecraft/tags/{folder}/mineable/pickaxe.json")))
                .unwrap()
        };
        assert_eq!(pickaxe("block"), tag_1_21);
        assert_eq!(pickaxe("blocks"), tag_1_20);
        // The 1.20 result is upgraded with the recipe: `item` becomes `id`.
        assert_eq!(report.recipes_upgraded, 2);
        assert_eq!(report.recipes_result_upgraded, 1);
        assert!(report.recipes_kept.is_empty(), "{:?}", report.recipes_kept);
        assert_eq!(report.recipes_old_result, 0);
        let stone: Value =
            serde_json::from_slice(&fs::read(carried.join("example/recipe/stone.json")).unwrap())
                .unwrap();
        assert_eq!(
            stone,
            json!({"type": "minecraft:crafting_shapeless",
                   "ingredients": ["minecraft:stone"],
                   "result": {"id": "example:stone"}})
        );

        let records = [Record {
            key: "example".into(),
            class: "content".into(),
            tier: "data".into(),
            jar: Some(jar.clone()),
            ..Default::default()
        }];
        // Even a green harness leaves it partial: it checks blocks and items only.
        let verdict = out.join("harness/result.json");
        fs::create_dir_all(verdict.parent().unwrap()).unwrap();
        fs::write(
            &verdict,
            br#"{"checks":{"blocks":{"passed":1,"failed":0}}}"#,
        )
        .unwrap();
        let rows = report::build(&records, &work);
        let row = &rows[0];
        assert_eq!(row.status, Status::Partial);
        assert!(row.old_layout);
        assert!(row.reason.contains("1.20 or older"), "{}", row.reason);
        assert!(!row.reason.contains("  "), "{}", row.reason);
        assert!(
            row.reason.contains("(what needs its code does not run)"),
            "{}",
            row.reason
        );
        let s = report::summary(&rows);
        assert_eq!((s.needing, s.carried, s.partial, s.later), (1, 1, 1, 0));

        // The dropped count is left out when none dropped, and plural past one.
        let report_file = out.join("carry-report.json");
        let carried_report: Value =
            serde_json::from_slice(&fs::read(&report_file).unwrap()).unwrap();
        for (n, says) in [
            (0, "(what needs its code"),
            (2, "(2 recipe results could not be upgraded"),
        ] {
            let mut c = carried_report.clone();
            c["recipes_old_result"] = json!(n);
            fs::write(&report_file, serde_json::to_vec(&c).unwrap()).unwrap();
            let reason = &report::build(&records, &work)[0].reason;
            assert!(reason.contains(says), "{reason}");
        }

        // An older build's report of the same jar carried nothing: not one Port can carry.
        fs::write(
            out.join("carry-report.json"),
            br#"{"old_layout":true,"copied":0}"#,
        )
        .unwrap();
        let rows = report::build(&records, &work);
        assert_eq!(rows[0].status, Status::NotYet);
        assert!(rows[0].plain.contains("1.20 or older"), "{}", rows[0].plain);
        let s = report::summary(&rows);
        assert_eq!((s.carried, s.ready, s.later), (0, 0, 1));
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A 1.21 jar's stale plural folder is not moved over its singular one.
    #[test]
    fn a_1_21_jar_keeps_its_stale_plural_folder_where_it_is() {
        let dir = temp_dir("new");
        let jar = dir.join("new.jar");
        let (stale, current) = (br#"{"values":["a:b"]}"#, br#"{"values":["a:c"]}"#);
        write_jar(
            &jar,
            &[
                ("data/example/tags/items/gems.json", stale),
                ("data/example/tags/item/gems.json", current),
                ("data/example/tags/item/ores.json", current),
            ],
        );
        let out = dir.join("out");
        let report = carry_alone(&jar, &out).unwrap();
        assert!(!report.old_layout);
        assert_eq!(report.folders_renamed, 0);
        let tag = |folder: &str| {
            fs::read(out.join(format!("carry/data/example/tags/{folder}/gems.json"))).unwrap()
        };
        assert_eq!(tag("item"), current);
        assert_eq!(tag("items"), stale);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A 1.20.1 Forge jar's data upgraded on the way in: result NBT to
    /// components, `forge:conditions` read and stripped, `data/forge/tags`
    /// migrated to `c:` with its references, legacy loot functions and
    /// conditions rewritten, biome modifiers moved under the mod, loot
    /// modifiers and unconvertible recipe NBT left out and counted.
    #[test]
    fn a_1_20_1_forge_jar_is_upgraded_as_it_carries() {
        let dir = temp_dir("forge1201");
        let jar = dir.join("old.jar");
        write_jar(
            &jar,
            &[
                (
                    "assets/example/blockstates/stone.json",
                    br#"{"variants":{"":{"model":"example:block/stone"}}}"#,
                ),
                // Result NBT with the keys vanilla's datafixer maps.
                (
                    "data/example/recipes/named.json",
                    br#"{"type":"minecraft:crafting_shapeless","ingredients":[{"tag":"forge:ingots/iron"}],"result":{"item":"example:stone","count":2,"nbt":"{display:{Name:'{\"text\":\"Old\"}'},Damage:3,Enchantments:[{id:\"minecraft:sharpness\",lvl:2s}],custom:1b}"}}"#,
                ),
                // Conditions that pass are stripped; ones that fail drop the file.
                (
                    "data/example/recipes/on.json",
                    br#"{"type":"minecraft:crafting_shapeless","forge:conditions":[{"type":"forge:mod_loaded","modid":"minecraft"}],"ingredients":[{"item":"minecraft:stone"}],"result":{"item":"example:stone"}}"#,
                ),
                (
                    "data/example/recipes/off.json",
                    br#"{"type":"minecraft:crafting_shapeless","forge:conditions":[{"type":"forge:mod_loaded","modid":"absent"}],"ingredients":[{"item":"minecraft:stone"}],"result":{"item":"example:stone"}}"#,
                ),
                // NBT that does not parse: left out, counted, never a white product.
                (
                    "data/example/recipes/broken.json",
                    br#"{"type":"minecraft:crafting_shapeless","ingredients":[{"item":"minecraft:stone"}],"result":{"item":"example:stone","nbt":"{oops"}}"#,
                ),
                // A vanilla recipe whose ingredient matches on NBT: no 26.3 form.
                (
                    "data/example/recipes/nbt_ingredient.json",
                    br#"{"type":"minecraft:crafting_shapeless","ingredients":[{"type":"forge:nbt","item":"minecraft:stone","nbt":"{}"}],"result":{"item":"example:stone"}}"#,
                ),
                (
                    "data/forge/tags/items/ingots/iron.json",
                    br##"{"values":["minecraft:iron_ingot","#forge:ingots/iron"]}"##,
                ),
                (
                    "data/example/loot_tables/blocks/stone.json",
                    br#"{"type":"minecraft:block","pools":[{"rolls":1,"entries":[{"type":"minecraft:item","name":"example:stone","functions":[{"function":"minecraft:set_nbt","tag":"{Damage:1}"},{"function":"minecraft:looting_enchant","count":{"min":0,"max":1}}],"conditions":[{"condition":"minecraft:entity_properties","entity":"killer","predicate":{}},{"condition":"minecraft:match_tool","predicate":{"enchantments":[{"enchantment":"minecraft:silk_touch","levels":{"min":1}}]}}]}]}]}"#,
                ),
                (
                    "data/forge/biome_modifier/ore.json",
                    br##"{"type":"forge:add_features","biomes":"#minecraft:is_overworld","features":"example:ore","step":"underground_ores"}"##,
                ),
                (
                    "data/example/forge/biome_modifier/custom.json",
                    br#"{"type":"forge:add_features","biomes":{"type":"example:filter"},"features":"example:ore","step":"underground_ores"}"#,
                ),
                (
                    "data/example/loot_modifiers/extra.json",
                    br#"{"type":"example:add_item"}"#,
                ),
                (
                    "data/example/worldgen/configured_feature/ore.json",
                    br#"{"type":"minecraft:ore","config":{"size":{"type":"minecraft:constant","value":8}}}"#,
                ),
            ],
        );
        let out = dir.join("out");
        // Only this mod and vanilla are loaded, so the absent-mod condition fails.
        let info = crate::jar::JarInfo {
            mod_id: "example".into(),
            ..Default::default()
        };
        let pack = Pack {
            loaded: &|m| m == "minecraft" || m == "example",
            mods: &|_| false,
        };
        let report = carry(&jar, &info, &out, None, &|_| true, &pack, &BTreeMap::new()).unwrap();
        let carried = out.join("carry/data");
        let read = |path: &str| -> Value {
            serde_json::from_slice(&fs::read(carried.join(path)).unwrap()).unwrap()
        };
        let named = read("example/recipe/named.json");
        assert_eq!(named["ingredients"], json!(["#c:ingots/iron"]));
        assert_eq!(named["result"]["id"], "example:stone");
        assert_eq!(
            named["result"]["components"],
            json!({
                "minecraft:custom_name": {"text": "Old"},
                "minecraft:damage": 3,
                "minecraft:enchantments": {"levels": {"minecraft:sharpness": 2}},
                "minecraft:custom_data": {"custom": 1},
            })
        );
        assert_eq!(report.recipes_result_upgraded, 2);
        let on = read("example/recipe/on.json");
        assert!(on.get("forge:conditions").is_none(), "{on}");
        assert_eq!(report.conditions_stripped, 1);
        assert_eq!(report.recipes_off, ["data/example/recipe/off.json"]);
        assert!(!carried.join("example/recipe/off.json").exists());
        assert_eq!(
            report.recipes_nbt_dropped,
            [
                "data/example/recipe/broken.json",
                "data/example/recipe/nbt_ingredient.json"
            ]
        );
        assert_eq!(report.recipes_old_result, 2);
        assert!(!carried.join("example/recipe/broken.json").exists());
        // The convention tag migrated, its self-reference rewritten too.
        assert_eq!(
            read("c/tags/item/ingots/iron.json"),
            json!({"values": ["minecraft:iron_ingot", "#c:ingots/iron"]})
        );
        assert_eq!(report.forge_tags_migrated, 1);
        assert_eq!(report.forge_tag_refs_rewritten, 2);
        // Legacy loot: set_nbt to components, looting renamed, killer
        // renamed, the silk-touch predicate in its new shape (and then
        // the named condition).
        let loot = read("example/loot_table/blocks/stone.json");
        let entry = &loot["pools"][0]["entries"][0];
        assert_eq!(
            entry["modifier"][0],
            json!({"type": "minecraft:set_components",
                   "components": {"minecraft:damage": 1}})
        );
        assert_eq!(
            entry["modifier"][1]["type"],
            "minecraft:enchanted_count_increase"
        );
        assert_eq!(entry["modifier"][1]["enchantment"], "minecraft:looting");
        assert_eq!(entry["condition"]["terms"][0]["entity"], "attacker");
        assert_eq!(
            entry["condition"]["terms"][1],
            json!("minecraft:tool/can_silk_touch")
        );
        assert_eq!(report.loot_legacy_upgraded, 4);
        // Biome modifiers: Forge's moved under the mod, the custom-filter
        // one left out and counted; loot modifiers likewise.
        assert!(
            carried
                .join("example/forge/biome_modifier/ore.json")
                .exists()
        );
        assert_eq!(report.biome_modifiers_carried, 1);
        assert_eq!(
            report.biome_modifiers_left,
            ["data/example/forge/biome_modifier/custom.json"]
        );
        assert_eq!(
            report.loot_modifiers_left,
            ["data/example/loot_modifiers/extra.json"]
        );
        // The wrapped constant provider is the bare number (the worldgen
        // upgrade then unwraps the feature's config around it).
        let ore = read("example/worldgen/configured_feature/ore.json");
        assert!(ore.to_string().contains("\"size\":8"), "{ore}");
        assert_eq!(report.worldgen_providers_unwrapped, 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// YUNG's pools carry comments, which Minecraft's lenient reader skips;
    /// the carry holds them as plain JSON. A comment marker inside a string
    /// stays, and text that is not JSON without its comments is refused.
    #[test]
    fn reads_json_with_comments_as_minecraft_does() {
        let name = "data/m/worldgen/template_pool/bridge.json";
        let mut bytes = br#"{
  // Pillar w/ chance of unlit beacon
  "elements": [ /* one */ {"weight": 20, "location": "m:a//b#c"} ], # done
  "fallback": "minecraft:empty"
}"#
        .to_vec();
        assert_eq!(unreadable(name, &mut bytes), None);
        let v: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            v,
            json!({"elements": [{"weight": 20, "location": "m:a//b#c"}],
                "fallback": "minecraft:empty"})
        );
        let mut plain = br#"{"a": "b\"//"}"#.to_vec();
        assert_eq!(unreadable(name, &mut plain), None);
        assert_eq!(plain, br#"{"a": "b\"//"}"#.to_vec());
        let mut broken = b"{\"a\": 1} trailing".to_vec();
        assert!(
            unreadable(name, &mut broken)
                .unwrap()
                .starts_with("does not parse")
        );
    }

    #[test]
    fn enter_block_criteria_name_their_blocks() {
        let mut a = json!({"criteria": {
            "dive": {"trigger": "minecraft:enter_block",
                "conditions": {"block": "m:giant_lily_pad"}},
            "swim": {"trigger": "minecraft:enter_block",
                "conditions": {"blocks": ["minecraft:water"]}},
            "has": {"trigger": "minecraft:recipe_unlocked",
                "conditions": {"recipe": "m:boat"}}}});
        assert!(upgrade_advancement(&mut a));
        assert_eq!(
            a["criteria"]["dive"]["conditions"],
            json!({"blocks": "m:giant_lily_pad"})
        );
        assert_eq!(
            a["criteria"]["swim"]["conditions"],
            json!({"blocks": ["minecraft:water"]})
        );
        assert_eq!(
            a["criteria"]["has"]["conditions"],
            json!({"recipe": "m:boat"})
        );
        // Already 26.3's: unchanged.
        assert!(!upgrade_advancement(&mut a));
        assert!(!upgrade_advancement(&mut json!({"parent": "m:root"})));
    }

    #[test]
    fn upgrades_ingredients() {
        let mut r = json!({"type": "minecraft:crafting_shaped", "pattern": ["##"],
            "key": {"#": {"item": "gem:gem"}, "s": {"tag": "c:rods/wooden"}},
            "result": {"id": "gem:gem_block", "count": 1}});
        assert!(upgrade_recipe(&mut r));
        assert_eq!(r["key"], json!({"#": "gem:gem", "s": "#c:rods/wooden"}));
        let mut custom = json!({"type": "gem:infuse", "ingredient": {"item": "gem:gem"}});
        assert!(!upgrade_recipe(&mut custom));
        let mut tag_list = json!({"type": "minecraft:smelting",
            "ingredient": [{"tag": "c:ores"}, {"item": "gem:gem"}]});
        assert!(!upgrade_recipe(&mut tag_list));
    }

    #[test]
    fn upgrades_loot_tables() {
        let mut slab = json!({"type": "minecraft:block", "pools": [{"rolls": 1.0, "entries": [{
            "type": "minecraft:item", "name": "m:slab",
            "functions": [{"function": "minecraft:set_count", "count": 2.0, "add": false,
                "conditions": [{"condition": "minecraft:block_state_property", "block": "m:slab",
                    "properties": {"type": "double"}}]},
                {"function": "minecraft:explosion_decay"}]}]}]});
        upgrade_loot(&mut slab);
        assert_eq!(
            slab["pools"][0]["entries"][0]["modifier"][0],
            json!({"type": "minecraft:set_count", "count": 2.0, "add": false,
                "condition": {"type": "minecraft:block_state_property", "block": "m:slab",
                    "properties": {"type": "double"}}})
        );
        let silk = json!({"condition": "minecraft:match_tool", "predicate": {"predicates": {
            "minecraft:enchantments": [{"enchantments": "minecraft:silk_touch", "levels": {"min": 1}}]}}});
        let shears = json!({"condition": "minecraft:match_tool", "predicate": {"items": "minecraft:shears"}});
        let mut glass = json!({"pools": [{"conditions": [silk.clone()], "entries": []},
            {"conditions": [{"condition": "minecraft:any_of", "terms": [silk, shears]},
                {"condition": "minecraft:survives_explosion"}], "entries": []}]});
        upgrade_loot(&mut glass);
        assert_eq!(
            glass["pools"][0]["condition"],
            "minecraft:tool/can_silk_touch"
        );
        assert_eq!(
            glass["pools"][1]["condition"],
            json!({"type": "minecraft:all_of", "terms": [
                {"type": "minecraft:any_of", "terms": ["minecraft:tool/can_silk_touch", "minecraft:tool/can_shear"]},
                {"type": "minecraft:survives_explosion"}]})
        );
        // A loot table already in 26.3's shape stays as it is.
        let mut new = glass.clone();
        upgrade_loot(&mut new);
        assert_eq!(new, glass);
    }

    /// Entity predicates in 26.3's keys, as its own tables write them; the
    /// 1.21 shape never matched in the game's loot code.
    #[test]
    fn entity_predicates_get_26_3_keys() {
        let mut t = json!({"pools": [{"rolls": 1, "entries": [{"type": "minecraft:item", "name": "m:hide",
        "functions": [{"function": "minecraft:furnace_smelt", "conditions": [{
            "condition": "minecraft:entity_properties", "entity": "this",
            "predicate": {"flags": {"is_on_fire": true}}}]}],
        "conditions": [
            {"condition": "minecraft:entity_properties", "entity": "this",
                "predicate": {"type": "minecraft:cow", "vehicle": {"type": "#minecraft:boats"},
                    "type_specific": {"type": "minecraft:frog", "variant": "minecraft:warm"}}},
            {"condition": "minecraft:damage_source_properties", "predicate": {
                "source_entity": {"type": "minecraft:player", "equipment": {"mainhand": {"items": "minecraft:shears"}}},
                "is_direct": true}},
            {"condition": "minecraft:entity_properties", "entity": "attacker",
                "predicate": {"type_specific": {"type": "minecraft:slime", "size": {"min": 2}}}},
            {"condition": "minecraft:entity_properties", "entity": "this",
                "predicate": {"type_specific": {"type": "sheep", "sheared": false, "color": "black"}}}
        ]}]}]});
        upgrade_loot(&mut t);
        let e = &t["pools"][0]["entries"][0];
        assert_eq!(
            e["modifier"][0]["condition"]["predicate"],
            json!({"minecraft:flags": {"is_on_fire": true}})
        );
        let c = &e["condition"]["terms"];
        assert_eq!(
            c[0]["predicate"],
            json!({"minecraft:entity_type": "minecraft:cow",
                "minecraft:vehicle": {"minecraft:entity_type": "#minecraft:boats"},
                "minecraft:components": {"minecraft:frog/variant": "minecraft:warm"}})
        );
        assert_eq!(
            c[1]["predicate"],
            json!({"source_entity": {"minecraft:entity_type": "minecraft:player",
                "minecraft:equipment": {"mainhand": {"items": "minecraft:shears"}}}, "is_direct": true})
        );
        assert_eq!(
            c[2]["predicate"],
            json!({"minecraft:type_specific/cube_mob": {"size": {"min": 2}}})
        );
        assert_eq!(
            c[3]["predicate"],
            json!({"minecraft:type_specific/sheep": {"sheared": false},
                "minecraft:components": {"minecraft:sheep/color": "black"}})
        );
        // Already 26.3's shape: unchanged.
        let again = t.clone();
        upgrade_loot(&mut t);
        assert_eq!(t, again);
    }

    #[test]
    fn types_bare_number_ranges() {
        // When Dungeons Arise's and Structory's chests: rolls and counts as
        // bare ranges, nested in each other or in a binomial.
        let mut chest = json!({"pools": [{"rolls": {"min": 1, "max": 2}, "bonus_rolls": 0,
            "entries": [{"type": "minecraft:item", "name": "minecraft:cod", "functions": [
                {"function": "minecraft:set_count", "count": {"min": 3, "max": {"min": 5, "max": 7}}},
                {"function": "minecraft:enchant_with_levels", "levels": {"type": "minecraft:binomial",
                    "n": {"min": 1, "max": 3}, "p": 0.5}},
                {"function": "minecraft:limit_count", "limit": {"min": {"min": 0, "max": 1}, "max": 4}},
                {"function": "minecraft:set_count", "count": 2,
                    "conditions": [{"condition": "minecraft:match_tool",
                        "predicate": {"count": {"min": 1, "max": 3}}}]}]}]}]});
        upgrade_loot(&mut chest);
        let uniform =
            |min: Value, max: Value| json!({"type": "minecraft:uniform", "min": min, "max": max});
        let pool = &chest["pools"][0];
        assert_eq!(pool["rolls"], uniform(json!(1), json!(2)));
        assert_eq!(pool["bonus_rolls"], 0);
        let modifiers = &pool["entries"][0]["modifier"];
        assert_eq!(
            modifiers[0]["count"],
            uniform(json!(3), uniform(json!(5), json!(7)))
        );
        assert_eq!(modifiers[1]["levels"]["n"], uniform(json!(1), json!(3)));
        // A range stays a range; its bounds are providers.
        assert_eq!(
            modifiers[2]["limit"],
            json!({"min": uniform(json!(0), json!(1)), "max": 4})
        );
        // An item predicate's count is a range too.
        assert_eq!(
            modifiers[3]["condition"]["predicate"]["count"],
            json!({"min": 1, "max": 3})
        );
        // Already typed, it stays as it is.
        let mut again = chest.clone();
        upgrade_loot(&mut again);
        assert_eq!(again, chest);
    }

    #[test]
    fn renames_ids_vanilla_renamed() {
        let mut recipe = json!({"type": "minecraft:crafting_shaped", "pattern": ["c"],
            "key": {"c": {"item": "minecraft:chain"}}, "result": {"id": "m:sign", "count": 1}});
        assert!(renamed_ids(&mut recipe));
        assert_eq!(recipe["key"]["c"]["item"], "minecraft:iron_chain");
        let mut rule = json!({"input_predicate": {"predicate_type": "minecraft:block_match",
            "block": "minecraft:chain"}, "output_state": {"id": "minecraft:chain",
            "properties": {"axis": "y"}}});
        assert!(renamed_ids(&mut rule));
        assert_eq!(rule["input_predicate"]["block"], "minecraft:iron_chain");
        assert_eq!(rule["output_state"]["id"], "minecraft:iron_chain");
        // Only whole ids: other blocks and mods' own chains stay.
        let mut other = json!([
            "minecraft:chain_command_block",
            "m:chain",
            "minecraft:iron_chain"
        ]);
        assert!(!renamed_ids(&mut other));
    }

    #[test]
    fn variant_models_are_the_ones_a_base_model_reaches() {
        let overrides = |edges: &[(&str, &str)]| {
            let mut map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
            for (from, to) in edges {
                map.entry((*from).into()).or_default().insert((*to).into());
            }
            map
        };
        let names = |set: BTreeSet<String>| set.into_iter().collect::<Vec<_>>();
        assert_eq!(
            names(variant_models(&overrides(&[
                ("gem", "glow"),
                ("glow", "bright")
            ]))),
            ["bright", "glow"]
        );
        assert!(variant_models(&overrides(&[("a", "b"), ("b", "a")])).is_empty());
        assert!(variant_models(&BTreeMap::new()).is_empty());
    }

    #[test]
    fn templates_from_blockstate_properties() {
        let door =
            json!({"variants": {"facing=east,half=lower,hinge=left,open=false,powered=false": {}}});
        assert_eq!(
            template("gem_door", &properties(&door)),
            Some("minecraft:oak_door")
        );
        // Models that ignore `powered`: still a door.
        let door = json!({"variants": {"facing=east,half=lower,hinge=left,open=false": {}}});
        assert_eq!(
            template("gem_door", &properties(&door)),
            Some("minecraft:oak_door")
        );
        let trapdoor = json!({"variants": {"facing=east,half=top,open=false": {}}});
        assert_eq!(
            template("gem_trapdoor", &properties(&trapdoor)),
            Some("minecraft:oak_trapdoor")
        );
        let sides = json!({"multipart": [{"when": {"north": "true"}}, {"when": {"east": "true"}},
            {"when": {"south": "true"}}, {"when": {"west": "true"}}]});
        assert_eq!(
            template("gem_pane", &properties(&sides)),
            Some("minecraft:glass_pane")
        );
        assert_eq!(
            template("gem_fence", &properties(&sides)),
            Some("minecraft:oak_fence")
        );
        let fence = json!({"multipart": [{"apply": {}}, {"when": {"north": "true"}, "apply": {}},
            {"when": {"east": "true"}}, {"when": {"south": "true"}}, {"when": {"west": "true"}},
            {"when": {"OR": [{"waterlogged": "true"}]}}]});
        assert_eq!(
            template("gem_fence", &properties(&fence)),
            Some("minecraft:oak_fence")
        );
        assert_eq!(
            template("gem_block", &properties(&json!({"variants": {"": {}}}))),
            Some("minecraft:stone")
        );
        // Walls and vines have the same sides and up; their values tell them apart.
        let wall = json!({"multipart": [{"when": {"up": "true"}},
            {"when": {"north": "low"}}, {"when": {"east": "tall"}},
            {"when": {"south": "low"}}, {"when": {"west": "low"}}]});
        assert_eq!(
            block_template("gem_wall", &wall),
            Some("minecraft:cobblestone_wall")
        );
        let vine = json!({"multipart": [{"when": {"up": "true"}},
            {"when": {"up": "false", "north": "false", "east": "false", "south": "false",
                "west": "false"}}, {"when": {"north": "true"}}]});
        assert_eq!(block_template("gem_vine", &vine), Some("minecraft:vine"));
        let odd = json!({"variants": {"charge=1,mode=fast": {}}});
        assert_eq!(template("gem_core", &properties(&odd)), None);
    }

    /// A small NeoForge jar carried over is a content mod Horizon loads.
    #[test]
    fn carried_jar_is_a_content_mod() {
        let dir = std::env::temp_dir().join(format!("horizon-port-pack-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let jar = dir.join("gem-1.0.jar");
        let mut zip = zip::ZipWriter::new(fs::File::create(&jar).unwrap());
        let files: &[(&str, &str)] = &[
            (
                "META-INF/neoforge.mods.toml",
                "license = \"MIT\"\n[[mods]]\nmodId = \"gem\"\nversion = \"1.0\"\ndisplayName = \"Gem\"\n",
            ),
            ("com/example/gem/Gem.class", "not real bytecode"),
            (
                "assets/gem/blockstates/gem_block.json",
                r#"{"variants": {"": {"model": "gem:block/gem_block"}}}"#,
            ),
            (
                "assets/gem/blockstates/gem_door.json",
                r#"{"variants": {"facing=east,half=lower,hinge=left,open=false,powered=false": {"model": "gem:block/gem_door"}}}"#,
            ),
            (
                "assets/gem/blockstates/gem_core.json",
                r#"{"variants": {"charge=1": {"model": "gem:block/gem_core"}}}"#,
            ),
            (
                "assets/gem/models/item/gem.json",
                r#"{"parent": "minecraft:item/generated", "textures": {"layer0": "gem:item/gem"},
                    "overrides": [{"predicate": {"minecraft:trim_type": 0.1}, "model": "gem:item/gem_glowing"}]}"#,
            ),
            // A look the gem's model switches to, not an item of its own.
            (
                "assets/gem/models/item/gem_glowing.json",
                r#"{"parent": "gem:item/gem"}"#,
            ),
            (
                "assets/gem/models/item/gem_block.json",
                r#"{"parent": "gem:block/gem_block"}"#,
            ),
            ("assets/gem/textures/item/gem.png", "png"),
            ("assets/gem/lang/en_us.json", r#"{"item.gem.gem": "Gem"}"#),
            (
                "data/gem/recipe/gem_block.json",
                r####"{"type": "minecraft:crafting_shaped", "pattern": ["###", "###", "###"],
                    "key": {"#": {"item": "gem:gem"}}, "result": {"id": "gem:gem_block", "count": 1}}"####,
            ),
            (
                "data/gem/recipe/infuse.json",
                r#"{"type": "gem:infuse", "ingredient": {"item": "gem:gem"}}"#,
            ),
            (
                "data/gem/loot_table/blocks/gem_block.json",
                r#"{"type": "minecraft:block", "pools": []}"#,
            ),
            (
                "data/minecraft/tags/block/mineable/pickaxe.json",
                r#"{"values": ["gem:gem_block"]}"#,
            ),
            ("data/c/tags/item/gems.json", r#"{"values": ["gem:gem"]}"#),
            (
                "data/gem/lithostitched/worldgen_modifier/houses.json",
                r#"{"type": "lithostitched:add_template_pool_elements",
                    "template_pools": "minecraft:village/plains/houses",
                    "elements": [{"weight": 2, "element": {"element_type": "minecraft:single_pool_element",
                    "location": "gem:hut", "projection": "rigid",
                    "processors": {"processors": [{"processor_type": "lithostitched:block_swap"}]}}}]}"#,
            ),
            (
                "data/minecraft/tags/worldgen/biome/has_structure/village_plains.json",
                r#"{"replace": true, "values": []}"#,
            ),
            // What the game would refuse: vanilla skips these files alone.
            ("assets/gem/lang/ry_UA.json", r#"{"item.gem.gem": "Gem"}"#),
            ("data/gem/tags/item/empty.json", ""),
            (
                "assets/gem/lang/de_de.json",
                "\u{feff}{\"item.gem.gem\": \"Juwel\"}",
            ),
        ];
        for (name, text) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();

        let info = crate::jar::read(&jar).unwrap();
        assert_eq!(
            (info.mod_id.as_str(), info.license.as_str()),
            ("gem", "MIT")
        );
        assert_eq!(info.census.classes, 1);
        let out = dir.join("work/mods/gem");
        let report = carry(
            &jar,
            &info,
            &out,
            None,
            &|_| true,
            &Pack {
                loaded: &|_| true,
                mods: &|_| false,
            },
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(report.copied, 16);
        let unreadable: Vec<&str> = report.unreadable.keys().map(String::as_str).collect();
        assert_eq!(
            unreadable,
            [
                "assets/gem/lang/ry_UA.json",
                "data/gem/tags/item/empty.json"
            ]
        );
        assert_eq!(report.outside.len(), 2);
        // A vanilla tag that replaces is kept as it is: the game honours it.
        let replacing: Value = serde_json::from_slice(
            &fs::read(out.join(
                "carry/data/minecraft/tags/worldgen/biome/has_structure/village_plains.json",
            ))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(replacing, json!({"replace": true, "values": []}));
        assert!(!out.join("carry/data/gem/tags/item/empty.json").exists());
        // A byte-order mark is dropped, the file kept.
        assert_eq!(
            fs::read(out.join("carry/assets/gem/lang/de_de.json")).unwrap()[0],
            b'{'
        );
        assert_eq!((report.recipes_upgraded, report.recipes_kept.len()), (1, 1));
        assert_eq!(report.item_definitions_added, 2);
        assert_eq!(report.blocks["gem_door"], "minecraft:oak_door");
        assert_eq!(report.blocks["gem_block"], "minecraft:stone");
        assert_eq!(
            report.blocks_unknown.keys().collect::<Vec<_>>(),
            ["gem_core"]
        );
        assert_eq!(report.items, 1);
        let carried = out.join("carry");
        assert!(!carried.join("com").exists());
        let recipe: Value = serde_json::from_slice(
            &fs::read(carried.join("data/gem/recipe/gem_block.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(recipe["key"]["#"], "gem:gem");
        // A lithostitched pool addition, as a file the game merges, upgraded
        // as the mod's own pools are.
        let added: Value = serde_json::from_slice(
            &fs::read(carried.join("data/gem/worldgen/template_pool/horizon_added/houses.json"))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            added["horizon:add_to"],
            json!(["minecraft:village/plains/houses"])
        );
        assert_eq!(
            added["elements"][0]["element"]["processors"],
            json!({"processors": []})
        );
        assert_eq!(
            report.worldgen_types.added_to["minecraft:village/plains/houses"],
            1
        );

        // Horizon's own reader accepts it: blocks and items declared, files fenced.
        let package = horizon_mod_package::Package::read(&carried).unwrap();
        let content = horizon_mod_package::Content::read(&carried, &package.manifest).unwrap();
        let blocks: Vec<&str> = content.blocks.iter().map(|b| b.id.as_str()).collect();
        assert_eq!(blocks, ["gem:gem_block", "gem:gem_door"]);
        assert_eq!(content.items.len(), 1);
        assert_eq!(content.items[0].id, "gem:gem");
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Without the oracle every item is a stick: the ones the vanilla armour tags name (directly
    /// or through the mod's own tag) are worn in their slot, one to a stack.
    #[test]
    fn armour_the_vanilla_armour_tags_name_is_worn_in_its_slot() {
        let dir = temp_dir("armor");
        let jar = dir.join("armor.jar");
        let model: &[u8] = br#"{"parent": "minecraft:item/generated"}"#;
        write_jar(
            &jar,
            &[
                ("assets/example/models/item/hat.json", model),
                ("assets/example/models/item/robe.json", model),
                ("assets/example/models/item/gem.json", model),
                (
                    "data/minecraft/tags/item/head_armor.json",
                    br#"{"values": ["example:hat"]}"#,
                ),
                (
                    "data/minecraft/tags/item/chest_armor.json",
                    br##"{"values": ["#example:armors/chest"]}"##,
                ),
                (
                    "data/example/tags/item/armors/chest.json",
                    br#"{"values": [{"id": "example:robe", "required": false}]}"#,
                ),
            ],
        );
        let out = dir.join("work/mods/example");
        carry_alone(&jar, &out).unwrap();
        let decl = |m: &str| -> Value {
            let f = out.join(format!("carry/data/example/horizon/item/{m}.json"));
            serde_json::from_slice(&fs::read(f).unwrap()).unwrap()
        };
        let worn = |slot: &str| {
            json!({"template": "minecraft:stick", "max_stack_size": 1,
                "components": {"minecraft:equippable": {"slot": slot}}})
        };
        let (hat, robe, gem) = (decl("hat"), decl("robe"), decl("gem"));
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(hat, worn("head"));
        assert_eq!(robe, worn("chest"));
        assert_eq!(gem, json!({"template": "minecraft:stick"}));
    }

    /// A mod shipping its files under other names than its id: the
    /// namespaces its own files name are its, compat files for other mods
    /// and a pack mod's namespace stay outside.
    #[test]
    fn claims_the_namespaces_its_files_name() {
        let dir = std::env::temp_dir().join(format!("horizon-port-pack-ns-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let jar = dir.join("towers-1.0.jar");
        let mut zip = zip::ZipWriter::new(fs::File::create(&jar).unwrap());
        let files: &[(&str, &str)] = &[
            (
                "META-INF/neoforge.mods.toml",
                "license = \"MIT\"\n[[mods]]\nmodId = \"towers\"\nversion = \"1.0\"\n",
            ),
            // Its tag addition names its structure; the structure names its pool.
            (
                "data/minecraft/tags/worldgen/structure/village.json",
                r#"{"values": ["towers_wg:tower"]}"#,
            ),
            (
                "data/towers_wg/worldgen/structure/tower.json",
                r#"{"type": "minecraft:jigsaw", "start_pool": "kaisyn:tower/start"}"#,
            ),
            ("data/kaisyn/structure/tower.nbt", "nbt"),
            (
                "data/towers_wg/tags/worldgen/biome/has_tower.json",
                r#"{"replace": true, "values": ["minecraft:plains"]}"#,
            ),
            (
                "assets/kaisyn/blockstates/brick.json",
                r#"{"variants": {}}"#,
            ),
            // Compat for a mod outside the pack, named by nothing of its own.
            ("data/wares/loot_table/crate.json", r#"{"pools": []}"#),
            // Tags for a mod outside the pack, named by its own model: no claim.
            (
                "data/create/tags/block/brittle.json",
                r#"{"values": ["kaisyn:brick"]}"#,
            ),
            (
                "assets/kaisyn/models/block/brick.json",
                r#"{"parent": "create:block/casing"}"#,
            ),
            // A pack mod's config naming the mod's sets, and a loader's file.
            (
                "data/cristel/config/towers.json",
                r#"{"sets": ["towers_wg:towns"]}"#,
            ),
            (
                "data/neoforge/loot_modifiers/global.json",
                r#"{"entries": ["towers_wg:x"]}"#,
            ),
        ];
        for (name, text) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let info = crate::jar::read(&jar).unwrap();
        let out = dir.join("work/mods/towers");
        let pack = Pack {
            loaded: &|_| true,
            mods: &|m| m == "cristel",
        };
        let report = carry(&jar, &info, &out, None, &|_| true, &pack, &BTreeMap::new()).unwrap();
        assert_eq!(report.namespaces, ["kaisyn", "towers_wg"]);
        assert_eq!(report.worldgen, 2);
        assert_eq!(
            report.outside,
            [
                "data/wares/loot_table/crate.json",
                "data/create/tags/block/brittle.json",
                "data/cristel/config/towers.json",
                "data/neoforge/loot_modifiers/global.json",
            ]
        );
        // No block is declared from another namespace's blockstate.
        assert!(report.blocks.is_empty());
        let carried = out.join("carry");
        let package = horizon_mod_package::Package::read(&carried).unwrap();
        assert_eq!(package.manifest.namespaces, ["kaisyn", "towers_wg"]);
        let content = horizon_mod_package::Content::read(&carried, &package.manifest).unwrap();
        assert!(
            content
                .files
                .contains(&"data/kaisyn/structure/tower.nbt".to_owned())
        );
        assert!(content.blocks.is_empty());
        // Its own tag that replaces is the same tag added to.
        let tag: Value = serde_json::from_slice(
            &fs::read(carried.join("data/towers_wg/tags/worldgen/biome/has_tower.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(tag, json!({"values": ["minecraft:plains"]}));
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Overrides make looks of the mod's own models only, and never of an item it registers.
    #[test]
    fn override_targets_lose_their_definition_only_when_they_are_looks() {
        let dir =
            std::env::temp_dir().join(format!("horizon-port-pack-looks-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let jar = dir.join("gem-1.0.jar");
        let mut zip = zip::ZipWriter::new(fs::File::create(&jar).unwrap());
        for (name, text) in [
            (
                "META-INF/neoforge.mods.toml",
                "license = \"MIT\"\n[[mods]]\nmodId = \"gem\"\nversion = \"1.0\"\n",
            ),
            (
                "assets/gem/models/item/gem.json",
                r#"{"overrides": [{"model": "gem:item/look"}, {"model": "gem:item/shard"},
                    {"model": "minecraft:item/vanilla_named"}, {"model": "item/unqualified"},
                    {"model": "other:item/foreign"}]}"#,
            ),
            ("assets/gem/models/item/look.json", "{}"),
            ("assets/gem/models/item/shard.json", "{}"),
            ("assets/gem/models/item/vanilla_named.json", "{}"),
            ("assets/gem/models/item/unqualified.json", "{}"),
            ("assets/gem/models/item/foreign.json", "{}"),
            (
                "assets/gem/models/item/left.json",
                r#"{"overrides": [{"model": "gem:item/right"}]}"#,
            ),
            (
                "assets/gem/models/item/right.json",
                r#"{"overrides": [{"model": "gem:item/left"}]}"#,
            ),
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let info = crate::jar::read(&jar).unwrap();
        let pack = Pack {
            loaded: &|_| true,
            mods: &|_| false,
        };
        let facts: Facts = serde_json::from_value(json!({"blocks": {}, "items": {
            "gem:shard": {"class": "net.minecraft.world.item.Item", "max_stack_size": 64, "rarity": "common"}}}))
        .unwrap();
        let defined = |out: &Path, m: &str| {
            out.join(format!("carry/assets/gem/items/{m}.json"))
                .exists()
        };
        let out = dir.join("with-facts");
        carry(
            &jar,
            &info,
            &out,
            Some(&facts),
            &|_| true,
            &pack,
            &BTreeMap::new(),
        )
        .unwrap();
        assert!(!defined(&out, "look"));
        for m in [
            "gem",
            "shard",
            "vanilla_named",
            "unqualified",
            "foreign",
            "left",
            "right",
        ] {
            assert!(defined(&out, m), "{m}");
        }
        let out = dir.join("no-facts");
        carry(&jar, &info, &out, None, &|_| true, &pack, &BTreeMap::new()).unwrap();
        assert!(!defined(&out, "look"));
        assert!(!defined(&out, "shard"));
        assert!(defined(&out, "left") && defined(&out, "right"));
        fs::remove_dir_all(&dir).unwrap();
    }

    /// The oracle's recipes that passed `neoforge:conditions` are upgraded like any vanilla recipe;
    /// recipes absent from the oracle stay outside.
    #[test]
    fn conditional_recipes_are_the_ones_neoforge_loaded() {
        let dir = std::env::temp_dir().join(format!(
            "horizon-port-pack-conditions-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let jar = dir.join("gem-1.0.jar");
        let mut zip = zip::ZipWriter::new(fs::File::create(&jar).unwrap());
        let recipe = |flag: &str| {
            json!({"type": "minecraft:stonecutting", "ingredient": {"item": "minecraft:stone"},
                "result": {"id": "minecraft:stone_slab", "count": 2},
                "neoforge:conditions": [{"type": "gem:flag", "flag": flag}]})
            .to_string()
        };
        let other_mod =
            json!({"type": "minecraft:stonecutting", "ingredient": {"item": "minecraft:stone"},
            "result": {"id": "minecraft:stone_slab", "count": 2},
            "neoforge:conditions": [{"type": "neoforge:mod_loaded", "modid": "absent"}]})
            .to_string();
        for (name, text) in [
            (
                "META-INF/neoforge.mods.toml",
                "license = \"MIT\"\n[[mods]]\nmodId = \"gem\"\nversion = \"1.0\"\n".to_owned(),
            ),
            ("data/gem/recipe/on.json", recipe("on")),
            ("data/gem/recipe/off.json", recipe("off")),
            ("data/gem/recipe/other.json", other_mod),
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let info = crate::jar::read(&jar).unwrap();
        let pack = Pack {
            loaded: &|m| m == "gem",
            mods: &|_| false,
        };
        let facts: Facts = serde_json::from_value(json!({"blocks": {}, "items": {},
            "recipes": {"gem:on": {"type": "minecraft:stonecutting"}}}))
        .unwrap();
        let out = dir.join("with-facts");
        let report = carry(
            &jar,
            &info,
            &out,
            Some(&facts),
            &|_| true,
            &pack,
            &BTreeMap::new(),
        )
        .unwrap();
        let on: Value =
            serde_json::from_slice(&fs::read(out.join("carry/data/gem/recipe/on.json")).unwrap())
                .unwrap();
        assert_eq!(on["ingredient"], json!("minecraft:stone"));
        assert!(on.get("neoforge:conditions").is_none());
        assert_eq!(
            report.recipes_off,
            ["data/gem/recipe/off.json", "data/gem/recipe/other.json"]
        );
        assert!(!out.join("carry/data/gem/recipe/off.json").exists());
        // Without the oracle: NeoForge's own conditions are read, a mod's own can't be.
        let out = dir.join("no-facts");
        let report = carry(&jar, &info, &out, None, &|_| true, &pack, &BTreeMap::new()).unwrap();
        assert_eq!(
            report.recipes_off,
            [
                "data/gem/recipe/on.json",
                "data/gem/recipe/off.json",
                "data/gem/recipe/other.json"
            ]
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Seeds place a block of another name (`BlockItem.getBlock`): the item is carried binding that block,
    /// and an item whose block is left out stays out.
    #[test]
    fn items_place_their_block_of_another_name() {
        let dir =
            std::env::temp_dir().join(format!("horizon-port-pack-seeds-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let jar = dir.join("gem-1.0.jar");
        let mut zip = zip::ZipWriter::new(fs::File::create(&jar).unwrap());
        zip.start_file(
            "META-INF/neoforge.mods.toml",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(b"license = \"MIT\"\n[[mods]]\nmodId = \"gem\"\nversion = \"1.0\"\n")
            .unwrap();
        zip.finish().unwrap();
        let info = crate::jar::read(&jar).unwrap();
        let block = |class: &str, item: &str| {
            json!({"class": [class, "net.minecraft.world.level.block.Block"], "properties": {}, "default": "",
                "item": item, "explosion_resistance": 3.0, "friction": 0.6, "speed_factor": 1.0,
                "jump_factor": 1.0, "states": {"": {"hardness": 2.0, "emission": 0, "requires_tool": false,
                    "map_color_id": 13, "sound": {"break": "wood"}, "outline": [[0, 0, 0, 1, 1, 1]],
                    "collision": [[0, 0, 0, 1, 1, 1]]}}})
        };
        let seeds = |b: &str| {
            json!({"class": "net.minecraft.world.item.ItemNameBlockItem", "max_stack_size": 64,
                "rarity": "common", "block": b})
        };
        let facts: Facts = serde_json::from_value(json!({
            "blocks": {
                "minecraft:oak_planks": block("net.minecraft.world.level.block.Block", "minecraft:oak_planks"),
                "gem:cabbages": block("gem.Cabbages", "gem:cabbage_seeds"),
            },
            "items": {"gem:cabbage_seeds": seeds("gem:cabbages"), "gem:lost_seeds": seeds("gem:lost")}
        }))
        .unwrap();
        let pack = Pack {
            loaded: &|_| true,
            mods: &|_| false,
        };
        let out = dir.join("out");
        let report = carry(
            &jar,
            &info,
            &out,
            Some(&facts),
            &|_| true,
            &pack,
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(
            report.items_unknown.keys().collect::<Vec<_>>(),
            ["lost_seeds"]
        );
        let carried = out.join("carry");
        let package = horizon_mod_package::Package::read(&carried).unwrap();
        let content = horizon_mod_package::Content::read(&carried, &package.manifest).unwrap();
        let item = content
            .items
            .iter()
            .find(|i| i.id == "gem:cabbage_seeds")
            .unwrap();
        assert_eq!(item.block.as_deref(), Some("gem:cabbages"));
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A jar entry whose name escapes through a Windows separator writes
    /// nothing: not into `carry`, not into `outside`, nowhere.
    #[test]
    fn entry_names_cannot_escape_the_output() {
        let dir =
            std::env::temp_dir().join(format!("horizon-port-pack-esc-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let jar = dir.join("evil-1.0.jar");
        let mut zip = zip::ZipWriter::new(fs::File::create(&jar).unwrap());
        for (name, text) in [
            (
                "META-INF/neoforge.mods.toml",
                "license = \"MIT\"\n[[mods]]\nmodId = \"evil\"\nversion = \"1.0\"\n",
            ),
            ("data/evil/recipe/..\\..\\..\\evil.json", "{}"),
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let info = crate::jar::read(&jar).unwrap();
        let out = dir.join("work/mods/evil");
        let pack = Pack {
            loaded: &|_| true,
            mods: &|_| false,
        };
        let report = carry(&jar, &info, &out, None, &|_| true, &pack, &BTreeMap::new()).unwrap();
        assert_eq!(report.copied, 0);
        assert!(report.outside.is_empty());
        assert!(!dir.join("evil.json").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A 1.21.1 model drawing vanilla's chain is carried with 26.3's
    /// `iron_chain` model and texture; other ids that start alike stay.
    #[test]
    fn carried_models_name_the_renamed_chain() {
        let dir =
            std::env::temp_dir().join(format!("horizon-port-pack-chain-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let jar = dir.join("pulley-1.0.jar");
        let mut zip = zip::ZipWriter::new(fs::File::create(&jar).unwrap());
        for (name, text) in [
            (
                "META-INF/neoforge.mods.toml",
                "license = \"MIT\"\n[[mods]]\nmodId = \"pulley\"\nversion = \"1.0\"\n",
            ),
            (
                "assets/pulley/models/block/pulley.json",
                r#"{"parent": "block/chain", "textures": {"0": "minecraft:block/chain",
                    "1": "item/chain", "2": "pulley:block/chain",
                    "3": "minecraft:block/chain_command_block_back"}}"#,
            ),
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let info = crate::jar::read(&jar).unwrap();
        let out = dir.join("work/mods/pulley");
        let pack = Pack {
            loaded: &|_| true,
            mods: &|_| false,
        };
        carry(&jar, &info, &out, None, &|_| true, &pack, &BTreeMap::new()).unwrap();
        let model: Value = serde_json::from_slice(
            &fs::read(out.join("carry/assets/pulley/models/block/pulley.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            model,
            json!({"parent": "minecraft:block/iron_chain", "textures": {
                "0": "minecraft:block/iron_chain", "1": "minecraft:item/iron_chain",
                "2": "pulley:block/chain", "3": "minecraft:block/chain_command_block_back"}})
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Tom's Simple Storage writes `"uvlock": "true"`: 1.21.1 read a block state variant with Gson, which
    /// took strings for booleans and numbers; 26.3's codec does not, and the whole block state failed.
    #[test]
    fn block_state_variants_take_strings_as_their_booleans_and_numbers() {
        let mut state = json!({"multipart": [{"apply": {"uvlock": "true", "x": "90",
            "model": "t:block/cable"}, "when": {"x": "1", "down": "false"}}],
            "variants": {"": [{"model": "t:a", "y": 180, "weight": "3"}]}});
        assert!(renamed_assets(&mut state));
        assert_eq!(
            state,
            json!({"multipart": [{"apply": {"uvlock": true, "x": 90, "model": "t:block/cable"},
                "when": {"x": "1", "down": "false"}}],
                "variants": {"": [{"model": "t:a", "y": 180, "weight": 3}]}})
        );
    }

    /// 1.21.1's farmland template (`dirt` and `top`) is 26.3's `template_cube_bottom_top_indented`, whose
    /// dirt is its `side` and `bottom` (26.3's farmland model).
    #[test]
    fn farmland_template_is_26_3s_indented_cube() {
        let mut model = json!({"parent": "block/template_farmland",
            "textures": {"dirt": "minecraft:block/gravel", "top": "m:block/raked"}});
        assert!(renamed_assets(&mut model));
        assert_eq!(
            model,
            json!({"parent": "minecraft:block/template_cube_bottom_top_indented", "textures": {
                "dirt": "minecraft:block/gravel", "side": "minecraft:block/gravel",
                "bottom": "minecraft:block/gravel", "top": "m:block/raked"}})
        );
    }
}
