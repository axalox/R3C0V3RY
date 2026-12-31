//! Texte et plan des documents ArtCraft sans image enregistrée.

use std::collections::HashSet;

use quick_xml::events::Event;
use serde_json::Value;

use crate::craft::{Craft, damaged, tree};
use crate::markup::{Out, TEXT_LIMIT};
use crate::office::finish;
use crate::preview::Text;

/// Profondeur maximale des arbres parcourus.
const DEPTH: usize = 64;

fn line(out: &mut Out, text: &str) {
    if out.text.len() >= TEXT_LIMIT {
        out.cut = true;
    } else if !text.trim().is_empty() {
        out.text.push_str(text);
        out.text.push('\n');
    }
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

/// Les éléments d'une liste, ou les valeurs d'une table à clés numériques,
/// dans l'ordre des numéros.
fn each(value: &Value) -> Vec<&Value> {
    match value {
        Value::Array(list) => list.iter().collect(),
        Value::Object(table) => {
            let mut entries: Vec<_> = table.iter().collect();
            entries.sort_by_key(|(key, _)| (key.parse::<u64>().unwrap_or(u64::MAX), *key));
            entries.into_iter().map(|(_, v)| v).collect()
        }
        _ => Vec::new(),
    }
}

fn named(out: &mut Out, label: &str, value: &Value) {
    for item in each(value) {
        let name = text(item, "name");
        if !name.is_empty() {
            line(out, &format!("{label}{name}"));
        }
    }
}

/// Toutes les chaînes rangées sous la clé `text`, les passages d'un même
/// paragraphe (`runs`) recollés.
fn strings(out: &mut Out, value: &Value, depth: usize) {
    if depth > DEPTH {
        return;
    }
    match value {
        Value::Object(table) => {
            if let Some(Value::Array(runs)) = table.get("runs") {
                let joined: String = runs.iter().map(|r| text(r, "text")).collect();
                line(out, &joined);
                return;
            }
            for (key, child) in table {
                match child {
                    Value::String(s) if key == "text" => line(out, s),
                    _ => strings(out, child, depth + 1),
                }
            }
        }
        Value::Array(list) => list.iter().for_each(|v| strings(out, v, depth + 1)),
        _ => {}
    }
}

fn slides(out: &mut Out, document: &Value) {
    for (index, slide) in each(&document["presentation"]["slides"]).iter().enumerate() {
        line(out, &format!("— Diapositive {} —", index + 1));
        strings(out, &slide["shapes"], 0);
    }
}

/// Les récits d'une mise en page, dans l'ordre de leur création.
fn stories(out: &mut Out, document: &Value) {
    for story in each(&document["stories"]) {
        line(out, text(story, "text"));
    }
}

fn node(out: &mut Out, nodes: &Value, id: &Value, seen: &mut HashSet<u64>, depth: usize) {
    let Some(number) = id.as_u64() else { return };
    // Un fichier abîmé peut boucler.
    if depth > DEPTH || !seen.insert(number) {
        return;
    }
    let found = &nodes[number.to_string().as_str()];
    line(out, text(found, "characters"));
    for child in each(&found["children"]) {
        node(out, nodes, child, seen, depth + 1);
    }
}

fn pages(out: &mut Out, document: &Value) {
    let mut seen = HashSet::new();
    for (index, id) in each(&document["pages"]).into_iter().enumerate() {
        line(out, &format!("— Page {} —", index + 1));
        node(out, &document["nodes"], id, &mut seen, 0);
    }
}

fn bins(out: &mut Out, folder: &Value, depth: usize) {
    if depth > DEPTH {
        return;
    }
    for child in each(&folder["children"]) {
        let bin = &child["Bin"];
        if !bin.is_null() {
            line(out, &format!("Chutier : {}", text(bin, "name")));
            bins(out, bin, depth + 1);
        }
    }
}

/// Le catalogue LightCraft : ses albums et les photos qu'il référence.
fn catalog(out: &mut Out, document: &Value) {
    let catalog = &document["catalog"];
    named(out, "Album : ", &catalog["albums"]);
    for photo in each(&catalog["photos"]) {
        let path = text(&photo["source"], "path");
        line(
            out,
            if path.is_empty() {
                text(photo, "file_name")
            } else {
                path
            },
        );
    }
}

fn film(out: &mut Out, document: &Value) {
    let project = &document["project"];
    bins(out, &project["root"], 0);
    for item in each(&project["items"]) {
        let sequence = item["kind"].get("Sequence").is_some();
        let label = if sequence { "Séquence : " } else { "" };
        line(out, &format!("{label}{}", text(item, "name")));
    }
}

fn effect(out: &mut Out, document: &Value) {
    for item in each(&document["items"]) {
        if text(&item["kind"], "type") != "Comp" {
            line(out, text(item, "name"));
            continue;
        }
        line(out, &format!("Composition : {}", text(item, "name")));
        for layer in each(&item["kind"]["layers"]) {
            line(out, &format!("  {}", text(layer, "name")));
            strings(out, &layer["props"], 0);
        }
    }
}

fn session(out: &mut Out, document: &Value) {
    for track in each(&document["tracks"]) {
        line(out, &format!("Piste : {}", text(track, "name")));
        let active = track["active_playlist"].as_u64().unwrap_or(0) as usize;
        for clip in each(&track["playlists"][active]["clips"]) {
            line(out, &format!("  {}", text(clip, "name")));
        }
    }
}

fn animation(out: &mut Out, document: &Value) {
    let document = &document["document"];
    for scene in each(&document["scenes"]) {
        line(out, &format!("Scène : {}", text(scene, "name")));
        named(out, "  Calque : ", &scene["timeline"]["layers"]);
        strings(out, scene, 0);
    }
    named(out, "Bibliothèque : ", &document["library"]);
}

fn cells(out: &mut Out, document: &Value) {
    for sheet in each(&document["sheets"]) {
        line(out, &format!("— {} —", text(sheet, "name")));
        // Les lignes sont réparties en bandes numérotées.
        for band in each(&sheet["cells"]["bands"]) {
            for row in each(&band["rows"]) {
                let values: Vec<String> = each(row)
                    .iter()
                    .map(|cell| match &cell["value"]["v"] {
                        Value::String(s) => s.clone(),
                        Value::Null => String::new(),
                        other => other.to_string(),
                    })
                    .collect();
                line(out, &values.join("\t"));
            }
        }
    }
}

/// Plan d'un document JSON déjà lu.
pub fn outline(craft: Craft, document: &Value) -> Result<Text, String> {
    let mut out = Out::default();
    let o = &mut out;
    match craft {
        Craft::Deck => slides(o, document),
        Craft::Design => stories(o, document),
        Craft::Fig => pages(o, document),
        Craft::Film => film(o, document),
        Craft::Effect => effect(o, document),
        Craft::Sound => session(o, document),
        Craft::Anim => animation(o, document),
        Craft::Texture => {
            named(o, "Jeu de textures : ", &document["texture_sets"]);
            named(o, "Calque : ", &document["layers"]);
        }
        Craft::Solid => named(o, "", &document["features"]),
        Craft::Grid => cells(o, document),
        Craft::Light => catalog(o, document),
        Craft::Stencil => {
            named(o, "Calque : ", &document["layers"]);
            strings(o, &document["shapes"], 0);
        }
        Craft::Vector | Craft::Photo | Craft::Material | Craft::Dxf => {}
    }
    if out.text.is_empty() {
        return Err("Ce document ne contient ni aperçu ni texte.".into());
    }
    finish(out)
}

/// Les graphes d'un paquet Substance et leurs paramètres, par identifiant.
fn graphs(bytes: &[u8]) -> Result<Text, String> {
    let source = String::from_utf8_lossy(bytes);
    let mut xml = quick_xml::Reader::from_str(&source);
    let mut path: Vec<Vec<u8>> = Vec::new();
    let mut out = Out::default();
    loop {
        let (element, open) = match xml.read_event() {
            Ok(Event::Start(e)) => (e, true),
            Ok(Event::Empty(e)) => (e, false),
            Ok(Event::End(_)) => {
                path.pop();
                continue;
            }
            Ok(Event::Eof) => break,
            Err(_) if !out.text.is_empty() => {
                out.cut = true;
                break;
            }
            Err(e) => return Err(damaged(e)),
            _ => continue,
        };
        if element.name().as_ref() == b"identifier"
            && let Some(value) = element
                .attributes()
                .flatten()
                .find(|a| a.key.as_ref() == b"v")
        {
            let label = match path.last().map(Vec::as_slice) {
                Some(b"graph" | b"fxmap" | b"function") => Some("Graphe : "),
                Some(b"paraminput") => Some("  Paramètre : "),
                _ => None,
            };
            if let Some(label) = label {
                let name = String::from_utf8_lossy(&value.value);
                line(&mut out, &format!("{label}{name}"));
            }
        }
        if open {
            path.push(element.name().as_ref().to_vec());
        }
    }
    if out.text.is_empty() {
        return Err("Aucun graphe dans ce paquet.".into());
    }
    finish(out)
}

/// Les textes d'un DXF, fait de paires de lignes « code, valeur ».
fn drawing(bytes: &[u8]) -> Result<Text, String> {
    if bytes.starts_with(b"AutoCAD Binary DXF") {
        return Err("Pas d'aperçu pour les DXF binaires.".into());
    }
    let source = match std::str::from_utf8(bytes) {
        Ok(utf8) => utf8.into(),
        Err(_) => encoding_rs::WINDOWS_1252.decode(bytes).0,
    };
    let mut out = Out::default();
    let mut lines = source.lines();
    let mut written = false;
    let mut pending = String::new();
    while let (Some(code), Some(value)) = (lines.next(), lines.next()) {
        match code.trim() {
            "0" => {
                line(&mut out, &pending.replace("\\P", "\n"));
                pending.clear();
                written = matches!(value.trim(), "TEXT" | "MTEXT" | "ATTRIB" | "ATTDEF");
            }
            // Les longs textes sont découpés : les codes 3 précèdent le 1.
            "1" | "3" if written => pending.push_str(value),
            _ => {}
        }
    }
    line(&mut out, &pending.replace("\\P", "\n"));
    if out.text.is_empty() {
        return Err("Aucun texte dans ce dessin DXF.".into());
    }
    finish(out)
}

pub fn show(craft: Craft, bytes: &[u8]) -> Result<Text, String> {
    match craft {
        Craft::Material => graphs(bytes),
        Craft::Dxf => drawing(bytes),
        _ => outline(craft, &tree(bytes)?),
    }
}
