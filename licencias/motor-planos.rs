//! Motor de la plataforma Planos de Sipnology.
//! Lee, dibuja, edita y escribe DWG/DXF con acadrust (MPL-2.0).
use acadrust::entities::*;
use acadrust::objects::ObjectType;
use acadrust::render::*;
use acadrust::tables::{DimStyle, Layer, TextStyle};
use acadrust::types::{Transform, Transparency, Vector2, Vector3};
use acadrust::*;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::result::Result;
use std::sync::Arc as Rc;
use wasm_bindgen::prelude::*;

type Cambio = (Handle, Option<Rc<EntityType>>, Option<Rc<EntityType>>);

#[wasm_bindgen]
pub struct Plano {
    doc: Box<CadDocument>,
    espacio: Option<String>,
    fuentes: Vec<(String, Vec<u8>)>,
    alias: Vec<(String, usize)>,
    deshacer: Vec<Vec<Cambio>>,
    rehacer: Vec<Vec<Cambio>>,
    orden: HashMap<u64, u32>,
    orden_max: u32,
    capas_ix: HashMap<String, u32>,
}

/// Geometria lista para la tarjeta grafica.
#[wasm_bindgen]
#[derive(Default)]
pub struct Escena {
    segs: Vec<f64>,
    seg_prim: Vec<u32>,
    tris: Vec<f64>,
    tri_prim: Vec<u32>,
    /// por primitiva: rgba, capa, capaPadre1, capaPadre2, orden(f32 bits), grosor(f32 bits), entidad, banderas
    prims: Vec<u32>,
    snaps: Vec<f64>,
    /// por punto: tipo, entidad, capa
    snap_info: Vec<u32>,
    ents: Vec<f64>,
    ent_tipo: Vec<u32>,
    cajas: Vec<f64>,
    meta: String,
}
#[wasm_bindgen]
impl Escena {
    pub fn segs(&self) -> Vec<f64> { self.segs.clone() }
    pub fn seg_prim(&self) -> Vec<u32> { self.seg_prim.clone() }
    pub fn tris(&self) -> Vec<f64> { self.tris.clone() }
    pub fn tri_prim(&self) -> Vec<u32> { self.tri_prim.clone() }
    pub fn prims(&self) -> Vec<u32> { self.prims.clone() }
    pub fn snaps(&self) -> Vec<f64> { self.snaps.clone() }
    pub fn snap_info(&self) -> Vec<u32> { self.snap_info.clone() }
    pub fn ents(&self) -> Vec<f64> { self.ents.clone() }
    pub fn ent_tipo(&self) -> Vec<u32> { self.ent_tipo.clone() }
    pub fn cajas(&self) -> Vec<f64> { self.cajas.clone() }
    pub fn meta(&self) -> String { self.meta.clone() }
}

fn err<E: std::fmt::Display>(e: E) -> String { e.to_string() }
fn v3(p: &Value) -> Vector3 { Vector3::new(p[0].as_f64().unwrap_or(0.0), p[1].as_f64().unwrap_or(0.0), 0.0) }
fn v2(p: &Value) -> Vector2 { Vector2::new(p[0].as_f64().unwrap_or(0.0), p[1].as_f64().unwrap_or(0.0)) }

fn color_json(c: &Color) -> Value {
    match c {
        Color::ByLayer | Color::None => json!("capa"),
        Color::ByBlock => json!("bloque"),
        c => match c.rgb() { Some((r, g, b)) => json!(format!("#{r:02x}{g:02x}{b:02x}")), None => json!("capa") },
    }
}
fn color_de(v: &Value) -> Option<Color> {
    if let Some(n) = v.as_i64() { return Some(Color::from_index(n as i16)); }
    let s = v.as_str()?;
    if s == "capa" { return Some(Color::ByLayer); }
    let h = s.strip_prefix('#')?;
    let n = u32::from_str_radix(h, 16).ok()?;
    let (r, g, b) = ((n >> 16) as u8, (n >> 8) as u8, n as u8);
    // los colores basicos van como indice, para que cualquier AutoCAD y sus estilos de trazado los entiendan
    Some(match (r, g, b) {
        (255, 0, 0) => Color::Index(1), (255, 255, 0) => Color::Index(2), (0, 255, 0) => Color::Index(3),
        (0, 255, 255) => Color::Index(4), (0, 0, 255) => Color::Index(5), (255, 0, 255) => Color::Index(6),
        _ => Color::Rgb { r, g, b },
    })
}
fn grosor_mm(l: &LineWeight) -> Value { match l { LineWeight::Value(v) => json!(*v as f64 / 100.0), _ => json!("capa") } }
fn grosor_de(v: &Value) -> Option<LineWeight> {
    if v.as_str() == Some("capa") { return Some(LineWeight::ByLayer); }
    const V: [i16; 24] = [0, 5, 9, 13, 15, 18, 20, 25, 30, 35, 40, 50, 53, 60, 70, 80, 90, 100, 106, 120, 140, 158, 200, 211];
    let x = (v.as_f64()? * 100.0).round() as i16;
    Some(LineWeight::Value(*V.iter().min_by_key(|y| (**y - x).abs())?))
}
fn escapa(s: &str) -> String {
    s.replace('\\', "\\\\").replace('{', "\\{").replace('}', "\\}").replace("\r\n", "\\P").replace('\n', "\\P")
}
fn tipo(e: &EntityType) -> &'static str {
    match e {
        EntityType::Line(_) => "Línea", EntityType::Circle(_) => "Círculo", EntityType::Arc(_) => "Arco",
        EntityType::Ellipse(_) => "Elipse", EntityType::Polyline(_) | EntityType::Polyline2D(_) | EntityType::Polyline3D(_) | EntityType::LwPolyline(_) => "Polilínea",
        EntityType::Text(_) | EntityType::MText(_) => "Texto", EntityType::Spline(_) => "Curva", EntityType::Dimension(_) => "Cota",
        EntityType::Hatch(_) => "Relleno", EntityType::Solid(_) => "Sólido 2D", EntityType::Face3D(_) => "Cara 3D",
        EntityType::Insert(_) => "Símbolo (bloque)", EntityType::Leader(_) | EntityType::MultiLeader(_) => "Llamada", EntityType::Point(_) => "Punto",
        EntityType::Viewport(_) => "Ventana", EntityType::RasterImage(_) => "Imagen", EntityType::Wipeout(_) => "Máscara", EntityType::Table(_) => "Tabla",
        EntityType::Ole2Frame(_) => "Objeto incrustado", EntityType::Unknown(_) | EntityType::Extended(_) => "Objeto especial (Civil 3D u otro)", _ => "Objeto",
    }
}
/// Objetos cuya geometria no se puede modificar sin arriesgar el dato original.
fn fijo(e: &EntityType) -> bool {
    matches!(e, EntityType::Unknown(_) | EntityType::Extended(_) | EntityType::Viewport(_) | EntityType::Ole2Frame(_) | EntityType::ViewBorder(_) | EntityType::SectionSymbol(_)
        | EntityType::Solid3D(_) | EntityType::Region(_) | EntityType::Body(_) | EntityType::Surface(_))
}
fn es_texto(e: Option<&EntityType>) -> bool {
    matches!(e, Some(EntityType::Text(_) | EntityType::MText(_) | EntityType::Hatch(_) | EntityType::Dimension(_) | EntityType::AttributeEntity(_) | EntityType::AttributeDefinition(_) | EntityType::MultiLeader(_) | EntityType::Table(_)))
}
/// Longitud y area de una polilinea con arcos.
fn mide_poli(v: &[LwVertex], cerrada: bool) -> (f64, f64) {
    let (mut l, mut a) = (0.0, 0.0);
    let n = v.len();
    if n < 2 { return (0.0, 0.0); }
    let o = v[0].location;
    for i in 0..n {
        let ult = i + 1 == n;
        let (p, q) = (v[i].location - o, v[(i + 1) % n].location - o);
        a += p.x * q.y - q.x * p.y;
        let c = ((q.x - p.x).powi(2) + (q.y - p.y).powi(2)).sqrt();
        let b = if ult && !cerrada { 0.0 } else { v[i].bulge };
        if b.abs() > 1e-12 {
            let ang = 4.0 * b.atan();
            let r = c * (1.0 + b * b) / (4.0 * b.abs());
            if !(ult && !cerrada) { l += r * ang.abs(); }
            a += b.signum() * r * r * (ang.abs() - ang.abs().sin());
        } else if !(ult && !cerrada) { l += c; }
    }
    (l, (a / 2.0).abs())
}

struct Tablas<'a> { d: &'a Plano, solo: bool }

#[wasm_bindgen]
impl Plano {
    #[wasm_bindgen(constructor)]
    pub fn new(datos: &[u8]) -> Result<Plano, String> {
        let doc = if datos.is_empty() {
            let mut d = CadDocument::new();
            d.header.insertion_units = 6;
            d
        } else if datos.starts_with(b"AC") {
            let v = datos.to_vec();
            match DwgReader::from_stream(std::io::Cursor::new(v.clone())).read() {
                Ok(d) => d,
                Err(_) => DwgReader::from_stream_with_options(std::io::Cursor::new(v), DwgReadOptions::failsafe()).read().ok().filter(|d| d.entities().next().is_some()).ok_or("el archivo está dañado o no es un DWG válido")?,
            }
        } else {
            DxfReader::from_reader(std::io::Cursor::new(datos.to_vec())).map_err(err)?.read().ok().filter(|d| d.entities().next().is_some()).ok_or("el archivo está dañado o no contiene dibujo")?
        };
        let mut p = Plano { doc: Box::new(doc), espacio: None, fuentes: vec![], alias: vec![], deshacer: vec![], rehacer: vec![], orden: HashMap::new(), orden_max: 0, capas_ix: HashMap::new() };
        p.indices();
        Ok(p)
    }
    fn indices(&mut self) {
        self.capas_ix = self.doc.layers.iter().enumerate().map(|(i, l)| (l.name.to_lowercase(), i as u32)).collect();
    }
    pub fn fuente(&mut self, nombre: &str, datos: &[u8]) { self.fuentes.push((nombre.to_string(), datos.to_vec())); }

    pub fn info(&self) -> String {
        let mut n: HashMap<&str, usize> = HashMap::new();
        for e in self.doc.entities() { *n.entry(e.common().layer.as_str()).or_default() += 1; }
        let capas: Vec<Value> = self.doc.layers.iter().map(|l| json!({
            "nombre": l.name, "color": color_json(&match l.color { Color::ByLayer => Color::Index(7), c => c }), "blanca": matches!(l.color, Color::Index(7)),
            "apagada": l.flags.off, "congelada": l.flags.frozen, "bloqueada": l.flags.locked, "imprime": l.is_plottable,
            "grosor": grosor_mm(&l.line_weight), "n": n.get(l.name.as_str()).copied().unwrap_or(0) })).collect();
        let mut hojas: Vec<(i16, Value)> = self.doc.objects.values().filter_map(|o| match o {
            ObjectType::Layout(l) if !l.name.eq_ignore_ascii_case("model") => Some((l.tab_order, json!({
                "nombre": l.name, "ancho": l.paper_width, "alto": l.paper_height, "giro": l.plot_rotation,
                "min": [l.min_limits.0, l.min_limits.1], "max": [l.max_limits.0, l.max_limits.1] }))),
            _ => None,
        }).collect();
        hojas.sort_by_key(|h| h.0);
        let imagenes = self.doc.entities().filter(|e| matches!(e, EntityType::RasterImage(_) | EntityType::Underlay(_))).count();
        let refs: Vec<&str> = self.doc.block_records.iter().filter(|b| b.flags.is_xref || b.flags.is_xref_overlay).map(|b| b.name()).collect();
        json!({ "version": format!("{:?}", self.doc.version), "unidades": self.doc.header.insertion_units, "actual": self.doc.header.current_layer_name,
            "capas": capas, "hojas": hojas.into_iter().map(|h| h.1).collect::<Vec<_>>(), "objetos": self.doc.entities().count(), "imagenes": imagenes, "refs": refs,
            "atras": self.deshacer.len(), "adelante": self.rehacer.len() }).to_string()
    }

    fn opciones(&self, solo: Option<&[f64]>) -> CompileOptions {
        let mut o = CompileOptions::default();
        o.space = match &self.espacio { Some(n) => DisplaySpace::Layout(n.clone()), None => DisplaySpace::Model };
        o.include_hidden_layers = true;
        o.curve_samples = false;
        o.max_hatch_pattern_lines = Some(60000);
        o.only = solo.map(|s| s.iter().map(|h| Handle::new(*h as u64)).collect());
        o.font_files = self.alias.iter().map(|(n, i)| (n.clone(), self.fuentes[*i].1.clone())).collect();
        o
    }
    /// Asigna una letra incluida a cada tipografia que el plano pide y no trae.
    fn resuelve_fuentes(&mut self, faltan: &[String]) -> bool {
        let mut nuevo = false;
        for f in faltan {
            let l = f.to_lowercase();
            if l.ends_with(".shx") || l.ends_with(".shp") || !l.contains(|c: char| c.is_alphabetic()) || self.alias.iter().any(|a| a.0 == l) { continue; }
            let base = l.trim_end_matches(".ttf").trim_end_matches(".otf").trim_end_matches(".ttc");
            let negrita = base.ends_with("bd") || base.contains("bold") || base.contains("blk") || base.contains("black") || base.ends_with("bi") || base.contains("impact");
            if let Some(i) = self.fuentes.iter().position(|x| x.0 == if negrita { "negrita" } else { "normal" }) { self.alias.push((l, i)); nuevo = true; }
        }
        nuevo
    }

    /// Compila todo el espacio (o solo los objetos indicados) a triangulos y segmentos.
    pub fn escena(&mut self, hoja: Option<String>, solo: Option<Vec<f64>>) -> Escena {
        if solo.is_none() { self.espacio = hoja; }
        let mut o = self.opciones(solo.as_deref());
        let mut s = compile(&self.doc, &o);
        if self.resuelve_fuentes(&s.missing_fonts.clone()) {
            o = self.opciones(solo.as_deref());
            s = compile(&self.doc, &o);
        }
        // enganches sobre la geometria continua, sin guiones de tipo de linea
        o.linetypes = Some(false);
        o.max_hatch_pattern_lines = Some(1);
        let c = compile(&self.doc, &o);
        let parcial = solo.is_some();
        let e = Tablas { d: self, solo: parcial }.arma(&s, &c);
        if !parcial {
            self.orden.clear();
            for p in e.prims.chunks_exact(8) {
                let h = e.ents[p[6] as usize] as u64;
                let k = f32::from_bits(p[4]) as u32;
                let v = self.orden.entry(h).or_insert(k);
                if k < *v { *v = k; }
                self.orden_max = self.orden_max.max(k);
            }
        }
        e
    }

    fn propios(&self) -> HashSet<Handle> {
        let bloque = match &self.espacio {
            None => self.doc.block_records.get("*Model_Space"),
            Some(n) => self.doc.objects.values().find_map(|o| match o { ObjectType::Layout(l) if &l.name == n => Some(l.block_record), _ => None })
                .and_then(|h| self.doc.block_records.iter().find(|b| b.handle == h)),
        };
        bloque.map(|b| b.entity_handles.iter().copied().collect()).unwrap_or_default()
    }

    fn registra<T>(&mut self, f: impl FnOnce(&mut CadDocument) -> Result<T, String>) -> Result<(T, Vec<Handle>), String> {
        let r = self.doc.begin_entity_change_recording();
        let res = f(&mut self.doc);
        self.doc.end_entity_change_recording();
        let antes = r.take_before_images();
        let cambios: Vec<Cambio> = antes.into_iter().map(|(h, a)| (h, a, self.doc.get_entity_arc(h))).filter(|c| c.1.is_some() || c.2.is_some()).collect();
        match res {
            Ok(v) => {
                let hs = cambios.iter().map(|c| c.0).collect();
                if !cambios.is_empty() { self.deshacer.push(cambios); self.rehacer.clear(); }
                Ok((v, hs))
            }
            Err(e) => { for (h, a, _) in cambios.into_iter().rev() { pone(&mut self.doc, h, a); } Err(e) }
        }
    }
    /// Deshace (atras = true) o rehace; devuelve los objetos que cambiaron.
    pub fn historia(&mut self, atras: bool) -> Vec<f64> {
        let Some(c) = (if atras { self.deshacer.pop() } else { self.rehacer.pop() }) else { return vec![] };
        let it: Vec<_> = if atras { c.iter().rev().map(|x| (x.0, x.1.clone())).collect() } else { c.iter().map(|x| (x.0, x.2.clone())).collect() };
        let hs = it.iter().map(|x| x.0.value() as f64).collect();
        for (h, e) in it { pone(&mut self.doc, h, e); }
        if atras { self.rehacer.push(c) } else { self.deshacer.push(c) }
        hs
    }
    pub fn pasos(&self) -> Vec<u32> { vec![self.deshacer.len() as u32, self.rehacer.len() as u32] }

    pub fn crear(&mut self, datos: &str) -> Result<Vec<f64>, String> {
        let v: Value = serde_json::from_str(datos).map_err(err)?;
        let espacio = self.espacio.clone();
        let lista: Vec<Value> = if let Some(a) = v.as_array() { a.clone() } else { vec![v] };
        let (hs, _) = self.registra(|d| {
            let mut out = vec![];
            for v in &lista {
                let mut e = construye(d, v)?;
                let c = e.common_mut();
                c.layer = v["capa"].as_str().unwrap_or("0").to_string();
                if let Some(x) = color_de(&v["color"]) { c.color = x; }
                if let Some(x) = grosor_de(&v["grosor"]) { c.line_weight = x; }
                if let Some(o) = v["transparencia"].as_f64() { c.transparency = Transparency::from_percent_points(o); }
                let h = agrega(d, e, &espacio)?;
                if matches!(d.get_entity(h), Some(EntityType::Dimension(_))) { d.build_dimension_block(h).map_err(err)?; }
                out.push(h.value() as f64);
            }
            Ok(out)
        })?;
        self.indices();
        Ok(hs)
    }
    pub fn borrar(&mut self, hs: Vec<f64>) -> Result<(), String> {
        self.registra(|d| { for h in &hs { d.remove_entity_arc(Handle::new(*h as u64)); } Ok(()) }).map(|_| ())
    }
    /// mueve/gira/escala con la matriz [a b c d e f] (x' = a x + c y + e). copia = deja el original.
    pub fn transformar(&mut self, hs: Vec<f64>, m: Vec<f64>, copia: bool) -> Result<Vec<f64>, String> {
        let espacio = self.espacio.clone();
        let mut t = Transform::from_scale(1.0);
        t.matrix.m[0][0] = m[0]; t.matrix.m[1][0] = m[1]; t.matrix.m[0][1] = m[2]; t.matrix.m[1][1] = m[3]; t.matrix.m[0][3] = m[4]; t.matrix.m[1][3] = m[5];
        let k = (m[0] * m[0] + m[1] * m[1]).sqrt();
        t.matrix.m[2][2] = k;
        let rigido = (k - 1.0).abs() < 1e-9;
        self.registra(|d| {
            let mut out = vec![];
            for h in &hs {
                let h = Handle::new(*h as u64);
                let Some(e) = d.get_entity(h) else { continue };
                if fijo(e) { continue; }
                let ident = t.is_identity();
                if copia {
                    let mut e = e.clone();
                    limpia(&mut e);
                    if !ident { e.as_entity_mut().apply_transform(&t); }
                    let cota = matches!(e, EntityType::Dimension(_));
                    if let EntityType::Dimension(x) = &mut e { x.base_mut().block_name.clear(); }
                    let n = agrega(d, e, &espacio)?;
                    if cota { d.build_dimension_block(n).map_err(err)?; }
                    out.push(n.value() as f64);
                } else {
                    let bloque = if let EntityType::Dimension(x) = e { Some(x.base().block_name.clone()) } else { None };
                    d.get_entity_mut(h).unwrap().as_entity_mut().apply_transform(&t);
                    if let Some(b) = bloque {
                        // el dibujo de la cota vive en su bloque propio: se mueve igual para conservar su aspecto
                        if rigido || d.build_dimension_block(h).is_err() {
                            let hijos: Vec<Handle> = d.block_records.get(&b).map(|r| r.entity_handles.clone()).unwrap_or_default();
                            for x in hijos { if let Some(e) = d.get_entity_mut(x) { e.as_entity_mut().apply_transform(&t); } }
                        }
                    }
                    out.push(h.value() as f64);
                }
            }
            Ok(out)
        }).map(|r| r.0)
    }
    /// Descompone bloques y polilineas en sus partes.
    pub fn separar(&mut self, hs: Vec<f64>) -> Result<Vec<f64>, String> {
        let espacio = self.espacio.clone();
        self.registra(|d| {
            let mut out = vec![];
            for h in &hs {
                let h = Handle::new(*h as u64);
                let Some(e) = d.get_entity(h).cloned() else { continue };
                if fijo(&e) { continue; }
                let capa = e.common().layer.clone();
                let color = e.common().color;
                let partes = d.explode_entity(&e);
                if partes.is_empty() { continue; }
                d.remove_entity_arc(h);
                for mut p in partes {
                    if matches!(e, EntityType::Insert(_)) {
                        if p.common().layer == "0" { p.common_mut().layer = capa.clone(); }
                        if p.common().color == Color::ByBlock { p.common_mut().color = color; }
                    }
                    limpia(&mut p);
                    out.push(agrega(d, p, &espacio)?.value() as f64);
                }
            }
            if out.is_empty() { return Err("Estos objetos no se pueden separar".into()); }
            Ok(out)
        }).map(|r| r.0)
    }
    /// Cambia capa, color, grosor, texto, altura, transparencia o geometria.
    pub fn cambiar(&mut self, hs: Vec<f64>, datos: &str) -> Result<(), String> {
        let v: Value = serde_json::from_str(datos).map_err(err)?;
        self.registra(|d| {
            for h in &hs {
                let h = Handle::new(*h as u64);
                let Some(e) = d.get_entity_mut(h) else { continue };
                let c = e.common_mut();
                if let Some(x) = v["capa"].as_str() { c.layer = x.to_string(); c.layer_handle = None; }
                if !v["color"].is_null() { if let Some(x) = color_de(&v["color"]) { c.color = x; c.color_name = None; c.color_book_handle = None; } }
                if !v["grosor"].is_null() { if let Some(x) = grosor_de(&v["grosor"]) { c.line_weight = x; } }
                if let Some(x) = v["transparencia"].as_f64() { c.transparency = Transparency::from_percent_points(x); }
                match e {
                    EntityType::Text(t) => {
                        if let Some(x) = v["texto"].as_str() { t.value = x.replace('\n', " "); }
                        if let Some(x) = v["altura"].as_f64() { t.height = x; }
                    }
                    EntityType::MText(t) => {
                        if let Some(x) = v["texto"].as_str() { t.value = escapa(x); }
                        if let Some(x) = v["altura"].as_f64() { t.rectangle_width *= x / t.height; t.height = x; }
                    }
                    EntityType::Circle(c) => {
                        if let Some(r) = v["radio"].as_f64() { c.radius = r; }
                    }
                    EntityType::Line(l) => {
                        if let Some(p) = v["vertice"].as_array() {
                            let q = v3(&p[1]);
                            let w = if p[0].as_u64() == Some(0) { &mut l.start } else { &mut l.end };
                            w.x = q.x; w.y = q.y;
                        }
                    }
                    EntityType::LwPolyline(l) => {
                        if let Some(p) = v["vertice"].as_array() {
                            let i = p[0].as_u64().unwrap_or(0) as usize;
                            if i < l.vertices.len() { l.vertices[i].location = v2(&p[1]); }
                        }
                    }
                    _ => {}
                }
            }
            Ok(())
        }).map(|_| ())
    }
    pub fn propiedades(&self, h: f64) -> String {
        let Some(e) = self.doc.get_entity(Handle::new(h as u64)) else { return "null".into() };
        let c = e.common();
        let capa = self.doc.layers.get(&c.layer);
        let mut r = json!({ "h": h, "tipo": tipo(e), "capa": c.layer, "color": color_json(&c.color), "grosor": grosor_mm(&c.line_weight),
            "transparencia": c.transparency.as_percent_points(), "fijo": fijo(e), "bloqueada": capa.is_some_and(|l| l.flags.locked) });
        let m = r.as_object_mut().unwrap();
        let mut pon = |k: &str, v: Value| { m.insert(k.into(), v); };
        match e {
            EntityType::Line(l) => { pon("longitud", json!(((l.end.x - l.start.x).powi(2) + (l.end.y - l.start.y).powi(2)).sqrt())); pon("puntos", json!([[l.start.x, l.start.y], [l.end.x, l.end.y]])); }
            EntityType::Circle(c) => { pon("radio", json!(c.radius)); pon("centro", json!([c.center.x, c.center.y])); pon("longitud", json!(std::f64::consts::TAU * c.radius)); pon("area", json!(std::f64::consts::PI * c.radius * c.radius)); }
            EntityType::Arc(a) => { let s = (a.end_angle - a.start_angle).rem_euclid(std::f64::consts::TAU); pon("radio", json!(a.radius)); pon("longitud", json!(a.radius * s)); }
            EntityType::LwPolyline(p) => {
                let (l, a) = mide_poli(&p.vertices, p.is_closed);
                pon("longitud", json!(l)); pon("cerrada", json!(p.is_closed));
                if p.is_closed { pon("area", json!(a)); }
                if p.vertices.len() <= 60 && p.normal.z > 0.99 { pon("puntos", json!(p.vertices.iter().map(|v| [v.location.x, v.location.y]).collect::<Vec<_>>())); }
            }
            EntityType::Hatch(x) => if let Some(a) = x.area() { pon("area", json!(a)); },
            EntityType::Text(t) => { pon("texto", json!(t.value)); pon("altura", json!(t.height)); }
            EntityType::MText(t) => { pon("texto", json!(acadrust::entities::mtext_format::parse_mtext(&t.value, true).to_plain_text())); pon("altura", json!(t.height)); }
            EntityType::Insert(i) => { pon("bloque", json!(i.block_name)); pon("atributos", json!(i.attributes.iter().map(|a| [a.tag.clone(), a.value.clone()]).collect::<Vec<_>>())); }
            EntityType::Dimension(d) => { pon("longitud", json!(d.base().actual_measurement)); }
            _ => {}
        }
        r.to_string()
    }
    /// Crea o cambia una capa.
    pub fn capa(&mut self, nombre: &str, datos: &str) -> Result<(), String> {
        let v: Value = serde_json::from_str(datos).map_err(err)?;
        let actual = self.doc.header.current_layer_name.clone();
        if !self.doc.layers.contains(nombre) {
            let mut l = Layer::new(nombre);
            l.handle = self.doc.allocate_handle();
            self.doc.layers.add(l).map_err(err)?;
        }
        let l = self.doc.layers.get_mut(nombre).ok_or("La capa no existe")?;
        if let Some(x) = v["visible"].as_bool() {
            if x { l.flags.frozen = false; l.flags.off = false; }
            else if nombre.eq_ignore_ascii_case(&actual) { l.flags.off = true; }
            else { l.flags.frozen = true; }
        }
        if let Some(x) = v["bloqueada"].as_bool() { l.flags.locked = x; }
        if let Some(x) = v["imprime"].as_bool() { l.is_plottable = x; }
        if let Some(x) = color_de(&v["color"]) { l.color = x; l.color_name = None; l.book_name = None; }
        self.indices();
        Ok(())
    }
    /// Escribe el archivo y lo vuelve a leer para comprobar que no se perdio nada.
    pub fn guardar(&self, formato: &str) -> Result<Vec<u8>, String> {
        let n = self.doc.entities().count();
        let dwg = formato == "dwg";
        let b = if dwg { DwgWriter::write_to_vec(&self.doc).map_err(err)? } else { DxfWriter::new(&self.doc).write_to_vec().map_err(err)? };
        if dwg {
            let r = DwgReader::from_stream(std::io::Cursor::new(b.clone())).read().map_err(err)?;
            let m = r.entities().count();
            if m != n || r.layers.len() != self.doc.layers.len() { return Err(format!("La comprobación no coincide ({n} objetos en pantalla, {m} en el archivo)")); }
        }
        Ok(b)
    }
}

fn pone(d: &mut CadDocument, h: Handle, e: Option<Rc<EntityType>>) {
    match (d.get_entity(h).is_some(), e) {
        (true, Some(e)) => { d.replace_entity_arc(h, e); }
        (false, Some(e)) => { d.restore_entity_arc(e); }
        (true, None) => { d.remove_entity_arc(h); }
        _ => {}
    }
}
fn limpia(e: &mut EntityType) {
    let c = e.common_mut();
    c.handle = Handle::NULL; c.owner_handle = Handle::NULL; c.reactors.clear(); c.xdictionary_handle = None; c.raw_record = None;
    match e {
        EntityType::Insert(i) => { i.seqend_handle = None; i.view_rep_handle = None; for a in &mut i.attributes { a.common.handle = Handle::NULL; a.common.owner_handle = Handle::NULL; a.common.reactors.clear(); a.common.xdictionary_handle = None; a.common.raw_record = None; } }
        EntityType::Hatch(h) => { h.is_associative = false; for p in &mut h.paths { p.boundary_handles.clear(); } }
        _ => {}
    }
}
fn agrega(d: &mut CadDocument, e: EntityType, espacio: &Option<String>) -> Result<Handle, String> {
    match espacio { None => d.add_entity(e), Some(n) => d.add_entity_to_layout(e, n) }.map_err(err)
}
fn estilo_texto(d: &mut CadDocument) -> String {
    const N: &str = "SIPNOLOGY";
    if !d.text_styles.contains(N) {
        let mut s = TextStyle::new(N);
        s.font_file = "arial.ttf".into();
        s.handle = d.allocate_handle();
        let _ = d.text_styles.add(s);
    }
    N.into()
}
fn estilo_cota(d: &mut CadDocument, alto: f64, dec: i16, sufijo: &str) -> String {
    let n = format!("SIPNOLOGY {} {}", format!("{alto:.4}").trim_end_matches('0').trim_end_matches('.'), dec);
    if !d.dim_styles.contains(&n) {
        let t = estilo_texto(d);
        let mut s = DimStyle::new(n.clone());
        s.handle = d.allocate_handle();
        s.dimscale = 1.0; s.dimtxt = alto; s.dimasz = alto * 0.9; s.dimgap = alto * 0.35; s.dimexe = alto * 0.5; s.dimexo = alto * 0.35; s.dimtad = 1; s.dimtih = false; s.dimtoh = false;
        s.dimdec = dec; s.dimzin = 0; s.dimlunit = 2; s.dimdsep = b'.' as i16; s.dimpost = if sufijo.is_empty() { String::new() } else { format!("<>{sufijo}") };
        s.dimtxsty_handle = d.text_styles.get(&t).map(|x| x.handle).unwrap_or(Handle::NULL);
        s.dimtxsty = t;
        let _ = d.dim_styles.add(s);
    }
    n
}
fn relleno(p: Vec<Vector2>) -> EntityType {
    let mut h = Hatch::solid();
    let mut b = BoundaryPath::external();
    b.add_edge(BoundaryEdge::Polyline(PolylineEdge::new(p, true)));
    b.flags.set_polyline(true);
    h.add_path(b);
    EntityType::Hatch(Box::new(h))
}
fn construye(d: &mut CadDocument, v: &Value) -> Result<EntityType, String> {
    let vacio = vec![];
    let p = v["p"].as_array().unwrap_or(&vacio);
    let falta = |n: usize| if p.len() < n { Err("Faltan puntos".to_string()) } else { Ok(()) };
    let poli = |cerrada: bool| { let mut l = LwPolyline::from_points(p.iter().map(v2).collect()); l.is_closed = cerrada; l };
    Ok(match v["tipo"].as_str().unwrap_or("") {
        "linea" => { falta(2)?; if p.len() == 2 { EntityType::Line(Line::from_points(v3(&p[0]), v3(&p[1]))) } else { EntityType::LwPolyline(poli(false)) } }
        "poli" => { falta(2)?; EntityType::LwPolyline(poli(v["cerrada"].as_bool().unwrap_or(false))) }
        "relleno" => { falta(3)?; relleno(p.iter().map(v2).collect()) }
        "circulo" => { falta(1)?; EntityType::Circle(Circle::from_center_radius(v3(&p[0]), v["radio"].as_f64().ok_or("Falta el radio")?)) }
        "elipse" => {
            falta(1)?;
            let (a, b) = (v["rx"].as_f64().unwrap_or(1.0), v["ry"].as_f64().unwrap_or(1.0));
            let (eje, k) = if a >= b { (Vector3::new(a, 0.0, 0.0), b / a) } else { (Vector3::new(0.0, b, 0.0), a / b) };
            EntityType::Ellipse(Ellipse::from_center_axes(v3(&p[0]), eje, k))
        }
        "flecha" => {
            falta(2)?;
            let mut q: Vec<Vector2> = p.iter().map(v2).collect();
            let n = q.len();
            let (a, b) = (q[n - 2], q[n - 1]);
            let l = ((b.x - a.x).powi(2) + (b.y - a.y).powi(2)).sqrt();
            let k = v["punta"].as_f64().unwrap_or(l * 0.2).min(l * 0.6);
            let cuello = Vector2::new(b.x + (a.x - b.x) * k / l, b.y + (a.y - b.y) * k / l);
            q.insert(n - 1, cuello);
            let mut w = LwPolyline::from_points(q);
            let i = w.vertices.len() - 2;
            w.vertices[i].start_width = k * 0.7;
            // con ancho cero el asta no se ve en algunos programas cuando la punta si lo tiene
            for j in 0..i { w.vertices[j].start_width = k * 0.05; w.vertices[j].end_width = k * 0.05; }
            EntityType::LwPolyline(w)
        }
        "nube" => {
            falta(3)?;
            let q: Vec<Vector2> = p.iter().map(v2).collect();
            let paso = v["paso"].as_f64().unwrap_or(1.0).max(1e-6);
            let n = q.len();
            let area: f64 = (0..n).map(|i| q[i].x * q[(i + 1) % n].y - q[(i + 1) % n].x * q[i].y).sum();
            let mut w = LwPolyline::new();
            w.is_closed = true;
            for i in 0..n {
                let (a, b) = (q[i], q[(i + 1) % n]);
                let l = ((b.x - a.x).powi(2) + (b.y - a.y).powi(2)).sqrt();
                let k = (l / paso).round().clamp(1.0, 400.0) as usize;
                for j in 0..k { let f = j as f64 / k as f64; w.add_point_with_bulge(Vector2::new(a.x + (b.x - a.x) * f, a.y + (b.y - a.y) * f), if area > 0.0 { 0.55 } else { -0.55 }); }
            }
            EntityType::LwPolyline(w)
        }
        "texto" => {
            falta(1)?;
            let mut t = MText::with_value(escapa(v["texto"].as_str().unwrap_or("")), v3(&p[0]));
            t.height = v["altura"].as_f64().unwrap_or(1.0);
            t.rectangle_width = v["ancho"].as_f64().unwrap_or(0.0);
            t.attachment_point = AttachmentPoint::TopLeft;
            t.rotation = v["giro"].as_f64().unwrap_or(0.0);
            t.style = estilo_texto(d);
            EntityType::MText(Box::new(t))
        }
        "cota" => {
            falta(3)?;
            let (a, b, c) = (v3(&p[0]), v3(&p[1]), v3(&p[2]));
            let est = estilo_cota(d, v["altura"].as_f64().unwrap_or(1.0), v["decimales"].as_i64().unwrap_or(2) as i16, v["sufijo"].as_str().unwrap_or(""));
            let mut x = DimensionAligned::new(a, b);
            let l = ((b.x - a.x).powi(2) + (b.y - a.y).powi(2)).sqrt();
            if l < 1e-12 { return Err("Los puntos son iguales".into()); }
            let (nx, ny) = (-(b.y - a.y) / l, (b.x - a.x) / l);
            let h = (c.x - a.x) * nx + (c.y - a.y) * ny;
            let def = Vector3::new(b.x + nx * h, b.y + ny * h, 0.0);
            x.definition_point = def;
            x.base.definition_point = def;
            x.base.actual_measurement = l;
            x.base.style_name = est;
            EntityType::Dimension(Box::new(Dimension::Aligned(x)))
        }
        x => return Err(format!("No sé dibujar «{x}»")),
    })
}

struct Contorno { anillos: Vec<Vec<[f64; 2]>>, x: f64, y: f64 }
impl ttf_parser::OutlineBuilder for Contorno {
    fn move_to(&mut self, x: f32, y: f32) { self.anillos.push(vec![[x as f64, y as f64]]); self.x = x as f64; self.y = y as f64; }
    fn line_to(&mut self, x: f32, y: f32) { self.anillos.last_mut().unwrap().push([x as f64, y as f64]); self.x = x as f64; self.y = y as f64; }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        let (x0, y0, a, b, x1, y1) = (self.x, self.y, a as f64, b as f64, x as f64, y as f64);
        for i in 1..=4 { let t = i as f64 / 4.0; let u = 1.0 - t; self.anillos.last_mut().unwrap().push([u * u * x0 + 2.0 * u * t * a + t * t * x1, u * u * y0 + 2.0 * u * t * b + t * t * y1]); }
        self.x = x1; self.y = y1;
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        let (x0, y0, a, b, c, d, x1, y1) = (self.x, self.y, a as f64, b as f64, c as f64, d as f64, x as f64, y as f64);
        for i in 1..=6 { let t = i as f64 / 6.0; let u = 1.0 - t; let k = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t]; self.anillos.last_mut().unwrap().push([k[0] * x0 + k[1] * a + k[2] * c + k[3] * x1, k[0] * y0 + k[1] * b + k[2] * d + k[3] * y1]); }
        self.x = x1; self.y = y1;
    }
    fn close(&mut self) {}
}
fn area(r: &[[f64; 2]]) -> f64 { (0..r.len()).map(|i| { let (a, b) = (r[i], r[(i + 1) % r.len()]); a[0] * b[1] - b[0] * a[1] }).sum::<f64>() / 2.0 }
fn dentro(p: [f64; 2], r: &[[f64; 2]]) -> bool {
    let mut d = false;
    for i in 0..r.len() { let (a, b) = (r[i], r[(i + 1) % r.len()]); if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] { d = !d; } }
    d
}
/// Triangulos de una letra, en unidades de la tipografia, y su avance.
fn letra(f: &ttf_parser::Face, ch: char) -> (Vec<[f64; 2]>, f64) {
    let g = f.glyph_index(ch).or_else(|| f.glyph_index('?')).unwrap_or(ttf_parser::GlyphId(0));
    let av = f.glyph_hor_advance(g).unwrap_or(0) as f64;
    let mut c = Contorno { anillos: vec![], x: 0.0, y: 0.0 };
    f.outline_glyph(g, &mut c);
    let an: Vec<Vec<[f64; 2]>> = c.anillos.into_iter().filter(|r| r.len() > 2).collect();
    let mut out = vec![];
    // TrueType: contornos exteriores en sentido horario (area negativa), huecos al reves
    for (i, r) in an.iter().enumerate() {
        if area(r) >= 0.0 { continue; }
        let mut pts = r.clone();
        let mut huecos = vec![];
        for (j, h) in an.iter().enumerate() { if i != j && area(h) > 0.0 && dentro(h[0], r) { huecos.push(pts.len() as u32); pts.extend_from_slice(h); } }
        let mut ix: Vec<u32> = vec![];
        earcut::Earcut::new().earcut(pts.iter().copied(), &huecos, &mut ix);
        out.extend(ix.into_iter().map(|k| pts[k as usize]));
    }
    (out, av)
}

impl<'a> Tablas<'a> {
    fn arma(&self, s: &Scene, continuo: &Scene) -> Escena {
        let p = self.d;
        let doc = &p.doc;
        let propios = p.propios();
        let mut e = Escena::default();
        let mut ent_ix: HashMap<u64, u32> = HashMap::new();
        let nada = u32::MAX;
        let capa_de = |n: &str| p.capas_ix.get(&n.to_lowercase()).copied().unwrap_or(nada);
        let mut ent = |h: Handle, ents: &mut Vec<f64>, cajas: &mut Vec<f64>| -> u32 {
            let h = if propios.contains(&h) { h.value() } else { 0 };
            *ent_ix.entry(h).or_insert_with(|| { ents.push(h as f64); cajas.extend([f64::MAX, f64::MAX, f64::MIN, f64::MIN]); (ents.len() - 1) as u32 })
        };
        let mut ultimo: Option<(usize, *const Handle, u64, u32, u32)> = None;
        let mut menores: HashMap<u64, u32> = HashMap::new();
        let mut prim = |e: &mut Escena, estilo: usize, capa: &str, rgb: [u8; 3], aci7: bool, op: f32, mm: f64, fondo: bool, src: &EntityRef, orden: u32, ent: &mut dyn FnMut(Handle, &mut Vec<f64>, &mut Vec<f64>) -> u32| -> u32 {
            let clave = (estilo, src.insert_path.as_ptr(), src.handle.value(), orden, fondo as u32);
            if ultimo == Some(clave) { return (e.prims.len() / 8 - 1) as u32; }
            ultimo = Some(clave);
            let sel = src.selection_handle();
            let k = ent(sel, &mut e.ents, &mut e.cajas);
            let ruta = |i: usize| src.insert_path.get(i).and_then(|h| doc.get_entity(*h)).map(|x| capa_de(&x.common().layer)).unwrap_or(nada);
            let c1 = ruta(0);
            let c2 = if src.insert_path.len() > 1 { ruta(src.insert_path.len() - 1) } else { nada };
            let ord = if self.solo {
                // al editar, el objeto conserva su lugar en el orden de dibujo
                let base = *menores.entry(sel.value()).or_insert(orden);
                let fino = (orden - base).min(31) as f32 / 32.0;
                match p.orden.get(&sel.value()) { Some(b) => *b as f32 + fino, None => p.orden_max as f32 + 1.0 + (sel.value() % 4096) as f32 + fino }
            } else { orden as f32 };
            let capa = if capa.is_empty() { doc.get_entity(src.handle).map(|x| capa_de(&x.common().layer)).unwrap_or(nada) } else { capa_de(capa) };
            let a = (op.clamp(0.0, 1.0) * 255.0) as u32;
            let rell = matches!(doc.get_entity(src.handle), Some(EntityType::Hatch(_) | EntityType::Solid(_) | EntityType::Face3D(_)));
            e.prims.extend([(rgb[0] as u32) | (rgb[1] as u32) << 8 | (rgb[2] as u32) << 16 | a << 24, capa, c1, c2, ord.to_bits(), (mm as f32).to_bits(), k, (aci7 as u32) | (fondo as u32) << 1 | (rell as u32) << 2]);
            (e.prims.len() / 8 - 1) as u32
        };
        let crece = |c: &mut Vec<f64>, k: u32, x: f64, y: f64| { let b = &mut c[k as usize * 4..k as usize * 4 + 4]; if x < b[0] { b[0] = x } if y < b[1] { b[1] = y } if x > b[2] { b[2] = x } if y > b[3] { b[3] = y } };
        let mut pts: Vec<[f64; 2]> = vec![];
        for t in &s.strokes {
            let st = &t.style;
            let k = prim(&mut e, Rc::as_ptr(st) as usize, &st.layer, st.rgb, st.aci7, st.opacity, if st.cosmetic { 0.0 } else { st.lineweight_mm }, false, &t.source, t.order, &mut ent);
            muestra(t, &mut pts);
            if pts.iter().any(|q| !q[0].is_finite() || !q[1].is_finite()) { continue; }
            let en = e.prims[k as usize * 8 + 6];
            let inf = t.path == DrawPath::Infinite;
            if pts.len() == 1 { let q = pts[0]; pts.push(q); }
            for w in pts.windows(2) { e.segs.extend([w[0][0], w[0][1], w[1][0], w[1][1]]); e.seg_prim.push(k); }
            if !inf { for q in &pts { crece(&mut e.cajas, en, q[0], q[1]); } }
        }
        for f in &s.fills {
            let st = &f.style;
            let k = prim(&mut e, Rc::as_ptr(st) as usize, &st.layer, st.rgb, st.aci7, st.opacity, 0.0, f.background, &f.source, f.order, &mut ent);
            let en = e.prims[k as usize * 8 + 6];
            for t in f.triangles.chunks_exact(3) {
                if t.iter().any(|q| !q.x.is_finite() || !q.y.is_finite()) { continue; }
                for q in t { e.tris.extend([q.x, q.y]); e.tri_prim.push(k); crece(&mut e.cajas, en, q.x, q.y); }
            }
        }
        let caras: HashMap<&str, ttf_parser::Face> = p.alias.iter().filter_map(|(n, i)| ttf_parser::Face::parse(&p.fuentes[*i].1, 0).ok().map(|f| (n.as_str(), f))).collect();
        let mut letras: HashMap<(&str, char), (Vec<[f64; 2]>, f64)> = HashMap::new();
        for g in &s.glyphs {
            let Some((nombre, cara)) = caras.get_key_value(g.font.as_str()) else { continue };
            let k = prim(&mut e, 1, "", g.rgb, g.aci7, g.opacity, 0.0, false, &g.source, g.order, &mut ent);
            let en = e.prims[k as usize * 8 + 6];
            // la altura de un texto en AutoCAD es la de sus mayusculas
            let cap = cara.glyph_index('H').and_then(|g| cara.glyph_bounding_box(g)).map(|b| b.y_max as f64).filter(|h| *h > 0.0).unwrap_or(cara.units_per_em() as f64 * 0.7);
            let u = g.height / cap;
            let fx = g.width_factor.abs() * u;
            let ancho: f64 = g.text.chars().map(|c| letras.entry((nombre, c)).or_insert_with(|| letra(cara, c)).1).sum::<f64>() * fx;
            let dx = match g.horizontal { 1 | 4 => -ancho * 0.5, 2 => -ancho, _ => 0.0 };
            let dy = match g.vertical { 2 | 4 => -g.height * 0.5, 3 => -g.height, _ => 0.0 };
            let (mut pluma, tg) = (0.0, g.oblique.tan());
            for c in g.text.chars() {
                let (tr, av) = &letras[&(*nombre, c)];
                for q in tr {
                    let (mut x, mut y) = (pluma + q[0] * fx + dx, q[1] * u + dy);
                    if g.backward { x = -x } if g.upside_down { y = -y }
                    x += y * tg;
                    let w = g.anchor + g.axis_x * x + g.axis_y * y;
                    e.tris.extend([w.x, w.y]); e.tri_prim.push(k); crece(&mut e.cajas, en, w.x, w.y);
                }
                pluma += av * fx;
            }
        }
        // puntos de enganche: 0 extremo, 1 medio, 2 centro, 3 cuadrante
        let mut pon = |e: &mut Escena, x: f64, y: f64, t: u32, en: u32, capa: u32| { if x.is_finite() && y.is_finite() { e.snaps.extend([x, y]); e.snap_info.extend([t, en, capa]); } };
        for t in &continuo.strokes {
            if t.dot || t.path == DrawPath::Infinite || es_texto(doc.get_entity(t.source.handle)) { continue; }
            if t.source.insert_path.iter().any(|h| matches!(doc.get_entity(*h), Some(EntityType::Dimension(_)))) { continue; }
            let en = ent(t.source.selection_handle(), &mut e.ents, &mut e.cajas);
            let capa = capa_de(&t.style.layer);
            if t.curves.is_empty() {
                for q in &t.points { pon(&mut e, q.x, q.y, 0, en, capa); }
                for w in t.points.windows(2) { pon(&mut e, (w[0].x + w[1].x) / 2.0, (w[0].y + w[1].y) / 2.0, 1, en, capa); }
                if t.closed && t.points.len() > 2 { let (a, b) = (t.points[0], t.points[t.points.len() - 1]); pon(&mut e, (a.x + b.x) / 2.0, (a.y + b.y) / 2.0, 1, en, capa); }
                continue;
            }
            for c in &t.curves {
                match c {
                    Curve::Line { start: a, end: b } => { pon(&mut e, a.x, a.y, 0, en, capa); pon(&mut e, b.x, b.y, 0, en, capa); pon(&mut e, (a.x + b.x) / 2.0, (a.y + b.y) / 2.0, 1, en, capa); }
                    Curve::Elliptic { center: o, u, v, start, sweep } => {
                        pon(&mut e, o.x, o.y, 2, en, capa);
                        let q = |t: f64| *o + *u * t.cos() + *v * t.sin();
                        if sweep.abs() > 6.28 { for i in 0..4 { let w = q(i as f64 * std::f64::consts::FRAC_PI_2); pon(&mut e, w.x, w.y, 3, en, capa); } }
                        else { for t in [*start, start + sweep] { let w = q(t); pon(&mut e, w.x, w.y, 0, en, capa); } }
                    }
                    Curve::Cubic { p0, p3, .. } => { pon(&mut e, p0.x, p0.y, 0, en, capa); pon(&mut e, p3.x, p3.y, 0, en, capa); }
                }
            }
        }
        // 1 texto, 2 bloque, 4 relleno, 8 no editable, 16 capa bloqueada
        e.ent_tipo = e.ents.iter().map(|h| match doc.get_entity(Handle::new(*h as u64)) {
            Some(x) => (matches!(x, EntityType::Text(_) | EntityType::MText(_)) as u32) | (matches!(x, EntityType::Insert(_)) as u32) << 1 | (matches!(x, EntityType::Hatch(_)) as u32) << 2 | (fijo(x) as u32) << 3 | (doc.layers.get(&x.common().layer).is_some_and(|l| l.flags.locked) as u32) << 4,
            None => 8,
        }).collect();
        let mut omitidos: HashMap<String, usize> = HashMap::new();
        for k in &s.skipped { *omitidos.entry(format!("{}: {}", k.kind, k.reason)).or_default() += 1; }
        e.meta = json!({ "omitidos": omitidos, "faltan": s.missing_fonts, "imagenes": s.pictures.len(), "mmHoja": s.sheet_units_per_mm }).to_string();
        e
    }
}
/// Puntos de un trazo; los arcos se dividen lo bastante fino para verse redondos al acercar.
fn muestra(t: &Stroke, out: &mut Vec<[f64; 2]>) {
    out.clear();
    if t.curves.is_empty() {
        out.extend(t.points.iter().map(|q| [q.x, q.y]));
        if t.closed && t.points.len() > 2 { out.push([t.points[0].x, t.points[0].y]); }
        return;
    }
    for c in &t.curves {
        let mut pon = |q: Vector3| { if out.last() != Some(&[q.x, q.y]) { out.push([q.x, q.y]); } };
        match c {
            Curve::Line { start, end } => { pon(*start); pon(*end); }
            Curve::Elliptic { center, u, v, start, sweep } => {
                let r = u.length().max(v.length());
                let vuelta = if r < 0.05 { 24.0 } else if r < 1.0 { 48.0 } else if r < 20.0 { 96.0 } else { 240.0 };
                let n = ((sweep.abs() / std::f64::consts::TAU * vuelta).ceil() as usize).max(2);
                for i in 0..=n { let a = start + sweep * i as f64 / n as f64; pon(*center + *u * a.cos() + *v * a.sin()); }
            }
            Curve::Cubic { p0, p1, p2, p3, weights: w } => {
                for i in 0..=16 { let t = i as f64 / 16.0; let u = 1.0 - t; let k = [u * u * u * w[0], 3.0 * u * u * t * w[1], 3.0 * u * t * t * w[2], t * t * t * w[3]]; let z = k[0] + k[1] + k[2] + k[3]; pon((*p0 * k[0] + *p1 * k[1] + *p2 * k[2] + *p3 * k[3]) * (1.0 / z)); }
            }
        }
    }
}
