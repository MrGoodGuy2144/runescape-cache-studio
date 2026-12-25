//! Descriptions of the config file layouts, and one decoder that reads all of them.
//!
//! A line is `opcode name type`. Types: `u8 i8 u16 i16 u24 u32 i32`, `v16 v32 vi16` (variable
//! length), `str`, `pstr` (text with a leading zero), `yes`/`no` (no data), `hexN`, `params`,
//! `[count]type` and `{a:type,b?flags&1:type}`. `@kind` marks a number that points at something.
use crate::core::Reader;
use anyhow::{Result, anyhow, bail, ensure};
use serde_json::{Map, Value, json};
use std::sync::OnceLock;

#[derive(Debug, Clone)]
pub enum Ty {
    U8, I8, U16, I16, U24, U32, I32, V16, V32, Vi16, Str, Pstr, Yes, No, Params,
    Hex(usize),
    List(Count, Box<Ty>),
    Rec(Vec<Field>),
    Ref(Box<Ty>, &'static str),
}
#[derive(Debug, Clone)]
pub enum Count { Fix(usize), Of(Box<Ty>) }
#[derive(Debug, Clone)]
pub struct Field { name: &'static str, when: Option<(&'static str, char, i64)>, ty: Ty }

pub struct Schema { ops: Vec<Option<(&'static str, Ty)>> }

fn word<'a>(s: &mut &'a str) -> &'a str {
    let n = s.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(s.len());
    let (a, b) = s.split_at(n);
    *s = b;
    a
}
fn parse_ty(s: &mut &'static str) -> Ty {
    let ty = if let Some(r) = s.strip_prefix('[') {
        *s = r;
        let w = word(s);
        let count = match w.parse() {
            Ok(n) => Count::Fix(n),
            Err(_) => Count::Of(Box::new(parse_ty(&mut { w }))),
        };
        *s = s.strip_prefix(']').expect("]");
        Ty::List(count, Box::new(parse_ty(s)))
    } else if let Some(r) = s.strip_prefix('{') {
        *s = r;
        let mut f = vec![];
        loop {
            let name = word(s);
            let mut when = None;
            if let Some(r) = s.strip_prefix('?') {
                *s = r;
                let on = word(s);
                let op = s.chars().next().unwrap();
                *s = &s[1..];
                when = Some((on, op, word(s).parse().unwrap()));
            }
            *s = s.strip_prefix(':').expect(":");
            f.push(Field { name, when, ty: parse_ty(s) });
            let c = s.chars().next().expect("}");
            *s = &s[1..];
            if c == '}' { break }
            assert_eq!(c, ',');
        }
        Ty::Rec(f)
    } else {
        match word(s) {
            "u8" => Ty::U8, "i8" => Ty::I8, "u16" => Ty::U16, "i16" => Ty::I16, "u24" => Ty::U24,
            "u32" => Ty::U32, "i32" => Ty::I32, "v16" => Ty::V16, "v32" => Ty::V32, "vi16" => Ty::Vi16,
            "str" => Ty::Str, "pstr" => Ty::Pstr, "yes" => Ty::Yes, "no" => Ty::No, "params" => Ty::Params,
            "morph" => parse_ty(&mut { MORPH }),
            w => Ty::Hex(w.strip_prefix("hex").unwrap_or_else(|| panic!("type {w}")).parse().unwrap()),
        }
    };
    if let Some(r) = s.strip_prefix('@') {
        *s = r;
        return Ty::Ref(Box::new(ty), word(s));
    }
    ty
}

impl Schema {
    fn parse(text: &'static str) -> Self {
        let mut ops = vec![];
        ops.resize_with(256, || None);
        for l in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let mut w = l.split_whitespace();
            let op: usize = w.next().unwrap().parse().unwrap();
            let name = w.next().unwrap();
            let mut t = w.next().unwrap();
            assert!(ops[op].is_none(), "{op} twice");
            ops[op] = Some((name, parse_ty(&mut t)));
            assert!(t.is_empty(), "leftover {t}");
        }
        Self { ops }
    }
    /// Where a field points, for example "item" or "model".
    pub fn field_ty(&self, name: &str) -> Option<&Ty> {
        self.ops.iter().flatten().find(|x| x.0 == name).map(|x| &x.1)
    }
    pub fn decode(&self, data: &[u8]) -> Result<Map<String, Value>> {
        let mut r = Reader::new(data);
        let mut m = Map::new();
        while r.remaining() > 0 {
            let at = r.pos;
            let op = r.u8()?;
            if op == 0 {
                break;
            }
            let (name, ty) = self.ops[op as usize]
                .as_ref()
                .ok_or_else(|| anyhow!("unknown field {op} at byte {at} (after {:?})", m.keys().next_back()))?;
            let v = read(&mut r, ty).map_err(|e| e.context(format!("field {name} at byte {at}")))?;
            m.insert(name.to_string(), v);
        }
        ensure!(r.remaining() == 0, "{} bytes left over", r.remaining());
        Ok(m)
    }
}

impl Ty {
    pub fn target(&self) -> Option<&'static str> {
        match self {
            Ty::Ref(_, k) => Some(k),
            Ty::List(_, t) => t.target(),
            _ => None,
        }
    }
    pub fn sub(&self, name: &str) -> Option<&Ty> {
        match self {
            Ty::Rec(f) => f.iter().find(|f| f.name == name).map(|f| &f.ty),
            Ty::List(_, t) | Ty::Ref(t, _) => t.sub(name),
            _ => None,
        }
    }
}

fn read(r: &mut Reader, ty: &Ty) -> Result<Value> {
    Ok(match ty {
        Ty::U8 => json!(r.u8()?),
        Ty::I8 => json!(r.i8()?),
        Ty::U16 => json!(r.u16()?),
        Ty::I16 => json!(r.i16()?),
        Ty::U24 => json!(r.u24()?),
        Ty::U32 => json!(r.u32()?),
        Ty::I32 => json!(r.i32()?),
        Ty::V16 => json!(r.var16()?),
        Ty::V32 => json!(r.var32()?),
        Ty::Vi16 => json!(r.vari16()?),
        Ty::Str => json!(r.string()?),
        Ty::Pstr => {
            ensure!(r.u8()? == 0, "text does not start with a zero");
            json!(r.string()?)
        }
        Ty::Yes => json!(true),
        Ty::No => json!(false),
        Ty::Hex(n) => json!(r.take(*n)?.iter().map(|b| format!("{b:02x}")).collect::<String>()),
        Ty::Params => {
            let mut m = Map::new();
            for _ in 0..r.u8()? {
                let kind = r.u8()?;
                let key = r.u24()?.to_string();
                m.insert(key, match kind {
                    0 => json!(r.i32()?),
                    1 => json!(r.string()?),
                    k => bail!("parameter type {k}"),
                });
            }
            Value::Object(m)
        }
        Ty::List(c, t) => {
            let n = match c {
                Count::Fix(n) => *n,
                Count::Of(t) => read(r, t)?.as_u64().unwrap_or(0) as usize,
            };
            let mut v = Vec::with_capacity(n.min(r.remaining()));
            for _ in 0..n {
                v.push(read(r, t)?);
            }
            Value::Array(v)
        }
        Ty::Rec(fields) => {
            let mut m = Map::new();
            for f in fields {
                if let Some((on, op, val)) = f.when {
                    let x = m.get(on).and_then(Value::as_i64).unwrap_or(0);
                    if !(if op == '&' { x & val != 0 } else { x == val }) {
                        continue;
                    }
                }
                m.insert(f.name.into(), read(r, &f.ty)?);
            }
            Value::Object(m)
        }
        Ty::Ref(t, _) => read(r, t)?,
    })
}

const MORPH: &str = "{unknown:u16,varbit:u24@varbit,varp:u16@varp,flags:u8,\
models?flags&1:[u8]{value:u8,entries:[u8]{a:u16,b:u16,model:v32@model,extra:[u8]u8}},\
head_models?flags&2:[u8]{value:u8,entries:[u8]{a:u16,b:u16,model:v32@model}},\
materials?flags&4:[u8]{value:u8,entries:[u8]{a:u16,b:u16,from:u16@material,to:u16@material}},\
colours?flags&8:[u8]{value:u8,entries:[u8]{a:u16,b:u16,from:u16@colour,to:u16@colour}},\
tints?flags&16:[u8]{value:u8,entries:[u8]{a:u16,b:u16,tint:u32}},default:u16}";

/// Which animation is used for standing, walking and so on.
const ANIMSET: &str = "
1 stand_walk {stand:v32@animation,walk:v32@animation}
2 walk_2 v32@animation
3 walk_3 v32@animation
4 walk_4 v32@animation
5 walk_5 v32@animation
6 run v32@animation
7 run_back v32@animation
8 run_left v32@animation
9 run_right v32@animation
26 unknown_26 {a:u8,b:u8}
27 unknown_27 v32@animation
38 turn v32@animation
39 turn_other_way v32@animation
40 walk_back v32@animation
41 walk_left v32@animation
42 walk_right v32@animation
43 extra_43 v32@animation
44 extra_44 v32@animation
45 extra_45 v32@animation
46 extra_46 v32@animation
47 extra_47 v32@animation
48 extra_48 v32@animation
49 extra_49 v32@animation
50 extra_50 v32@animation
51 extra_51 v32@animation
52 stand_variations [u8]{animation:v32@animation,weight:u8,unknown:u8}
53 unknown_53 yes
54 unknown_54 {a:u8,b:u8}
";

const ITEM: &str = "
1 model v32@model
2 name str
3 buff_effect str
4 icon_zoom u16
5 icon_pitch u16
6 icon_yaw u16
7 icon_x i16
8 icon_y i16
9 models [u8]v32@model
10 unknown_10 u16
11 stackable yes
12 value i32
13 equip_slot u8
14 equip_type u8
15 unknown_15 yes
16 members yes
18 stack_size u16
23 male_model v32@model
24 male_model_2 v32@model
25 female_model v32@model
26 female_model_2 v32@model
27 unknown_27 u8
30 ground_option_1 str
31 ground_option_2 str
32 ground_option_3 str
33 ground_option_4 str
34 ground_option_5 str
35 option_1 str
36 option_2 str
37 option_3 str
38 option_4 str
39 option_5 str
40 recolour [v16]{from:u16@colour,to:u16@colour}
41 retexture [v16]{from:u16@material,to:u16@material}
42 recolour_palette [v16]{index:u8,colour:i8}
43 name_colour u32
44 recolour_slots u16
45 retexture_slots u16
65 tradeable yes
69 ge_buy_limit i32
78 male_model_3 v32@model
79 female_model_3 v32@model
90 male_head v32@model
91 female_head v32@model
92 male_head_2 v32@model
93 female_head_2 v32@model
94 category u16@category
95 icon_roll u16
96 dummy_type u8
97 note_of_old u16@item
98 note_template_old u16@item
100 stack_1_old {item:u16@item,from:u16}
101 stack_2_old {item:u16@item,from:u16}
102 stack_3_old {item:u16@item,from:u16}
103 stack_4_old {item:u16@item,from:u16}
104 stack_5_old {item:u16@item,from:u16}
105 stack_6_old {item:u16@item,from:u16}
106 stack_7_old {item:u16@item,from:u16}
107 stack_8_old {item:u16@item,from:u16}
108 stack_9_old {item:u16@item,from:u16}
109 stack_10_old {item:u16@item,from:u16}
110 scale_x u16
111 scale_y u16
112 scale_z u16
113 ambient i8
114 contrast i8
115 team u8
121 lent_of_old u16@item
122 lent_template_old u16@item
125 male_offset {x:i8,y:i8,z:i8}
126 female_offset {x:i8,y:i8,z:i8}
127 ground_cursor_a {option:u8,cursor:u16@cursor}
128 ground_cursor_b {option:u8,cursor:u16@cursor}
129 cursor_a {option:u8,cursor:u16@cursor}
130 cursor_b {option:u8,cursor:u16@cursor}
132 quests [v16]{unknown:u8,quest:u16@quest}
134 pick_size_shift u8
139 bound_of_old u16@item
140 bound_template_old u16@item
142 ground_cursor_1 u16@cursor
143 ground_cursor_2 u16@cursor
144 ground_cursor_3 u16@cursor
145 ground_cursor_4 u16@cursor
146 ground_cursor_5 u16@cursor
150 cursor_1 u16@cursor
151 cursor_2 u16@cursor
152 cursor_3 u16@cursor
153 cursor_4 u16@cursor
154 cursor_5 u16@cursor
156 dummy yes
157 random_ground_position yes
161 shard_of_old u16@item
162 shard_template_old u16@item
163 shards_needed u16
164 shard_name str
165 never_stackable yes
167 unknown_167 yes
168 unknown_168 yes
178 has_big_value yes
181 big_value {high:u32,low:u32}
182 note_icon u24@item
190 stack_1 {item:u24@item,from:u16}
191 stack_2 {item:u24@item,from:u16}
192 stack_3 {item:u24@item,from:u16}
193 stack_4 {item:u24@item,from:u16}
194 stack_5 {item:u24@item,from:u16}
195 stack_6 {item:u24@item,from:u16}
196 stack_7 {item:u24@item,from:u16}
197 stack_8 {item:u24@item,from:u16}
198 stack_9 {item:u24@item,from:u16}
199 stack_10 {item:u24@item,from:u16}
201 note_of u24@item
202 note_template u24@item
203 lent_of u24@item
204 lent_template u24@item
205 bound_of u24@item
206 bound_template u24@item
207 shard_of u24@item
208 shard_template u24@item
249 params params";

const NPC: &str = "
1 models [v16]v32@model
2 name str
3 examine str
8 unknown_8 u8
11 unknown_11 u8
12 size u8
26 unknown_26 u16
27 unknown_27 u16
30 option_1 str
31 option_2 str
32 option_3 str
33 option_4 str
34 option_5 str
40 recolour [v16]{from:u16@colour,to:u16@colour}
41 retexture [v16]{from:u16@material,to:u16@material}
42 recolour_palette [v16]i8
44 recolour_slots u16
45 retexture_slots u16
60 head_models [v16]v32@model
93 on_minimap no
95 combat_level u16
97 scale_xz u16
98 scale_y u16
99 unknown_99 yes
100 ambient i8
101 contrast i8
102 head_icon u16
103 unknown_103 u16
106 variants_old {varbit:u16@varbit,varp:u16@varp,npcs:[v16]u16@npc,default:u16@npc,unknown:u16}
107 clickable no
109 slow_walk no
111 animate_idle no
113 shadow_colours {from:u16,to:u16}
114 shadow_alpha {from:i8,to:i8}
118 variants_2_old {varbit:u16@varbit,varp:u16@varp,fallback:u16@npc,npcs:[v16]u16@npc,default:u16@npc,unknown:u16}
119 movement i8
120 unknown_120 {a:u16,b:u16,c:u16,d:u8}
121 model_offsets [v16]hex4
123 icon_height u16
125 spawn_direction i8
127 animation_set u16@animset
128 movement_type i8
134 sounds {a:u16@sound,b:u16@sound,c:u16@sound,d:u16@sound,range:u8}
135 cursor_a {option:u8,cursor:u16@cursor}
136 cursor_b {option:u8,cursor:u16@cursor}
137 attack_cursor u16@cursor
138 army_icon v32
140 unknown_140 u8
141 unknown_141 yes
142 map_function u16
143 unknown_143 yes
150 members_option_1 str
151 members_option_2 str
152 members_option_3 str
153 members_option_4 str
154 members_option_5 str
155 tint {hue:i8,saturation:i8,lightness:i8,strength:i8}
158 unknown_158 yes
159 unknown_159 no
160 quests [v16]u16@quest
162 unknown_162 yes
163 unknown_163 u8
164 unknown_164 {a:u16,b:u16}
165 unknown_165 u8
168 unknown_168 u8
169 unknown_169 no
170 cursor_1 u16@cursor
171 cursor_2 u16@cursor
172 cursor_3 u16@cursor
173 cursor_4 u16@cursor
174 cursor_5 u16@cursor
175 cursor_6 u16@cursor
178 unknown_178 yes
179 click_box {x1:vi16,y1:vi16,z1:vi16,x2:vi16,y2:vi16,z2:vi16}
180 unknown_180 u8
181 unknown_181 {a:u16,b:u8}
182 unknown_182 yes
183 unknown_183 u8
184 unknown_184 u8
185 unknown_185 yes
187 variants {varbit:u24@varbit,varp:u16@varp,npcs:[v16]u16@npc,default:u16@npc,unknown:u16}
188 variants_2 {varbit:u24@varbit,varp:u16@varp,fallback:u16@npc,npcs:[v16]u16@npc,default:u16@npc,unknown:u16}
189 customisation morph
219 unknown_219 u8
249 params params
253 unknown_253 u8";

const OBJECT: &str = "
1 models [u8]{shape:u8,models:[u8]v32@model}
2 name str
3 examine str
5 models_low {models:[u8]{shape:u8,models:[u8]v32@model},rest:[u8][2]v32@model}
14 width u8
15 length u8
17 walkable yes
18 allows_line_of_sight yes
19 interactive u8
21 follows_ground yes
22 unknown_22 yes
23 occludes no
24 animation v32@animation
27 blocks_movement yes
28 wall_offset u8
29 ambient i8
30 option_1 str
31 option_2 str
32 option_3 str
33 option_4 str
34 option_5 str
39 contrast i8
40 recolour [v16]{from:u16@colour,to:u16@colour}
41 retexture [v16]{from:u16@material,to:u16@material}
42 recolour_palette [v16]i8
44 recolour_slots u16
45 retexture_slots u16
54 unknown_54 yes
55 unknown_55 yes
56 unknown_56 yes
57 unknown_57 yes
60 map_icon_old u16
62 mirrored yes
64 unknown_64 yes
65 scale_x u16
66 scale_y u16
67 scale_z u16
68 map_scene_old u16
69 blocked_sides u8
70 offset_x i16
71 offset_y i16
72 offset_z i16
73 unknown_73 yes
74 unknown_74 yes
75 holds_items u8
77 variants_old {varbit:u16@varbit,varp:u16@varp,objects:[v16]v32@object,default:v32@object}
78 sound {sound:u16@sound,range:u8}
79 background_sounds {min:u16,max:u16,range:u8,sounds:[v16]u16@sound}
81 unknown_81 u8
82 unknown_82 yes
88 unknown_88 yes
89 unknown_89 yes
90 unknown_90 yes
91 members yes
92 variants_2_old {varbit:u16@varbit,varp:u16@varp,fallback:v32@object,objects:[v16]v32@object,default:v32@object}
93 tilt {x:i8,z:i8}
94 under_water yes
95 ceiling_offset i16
96 unknown_96 yes
97 ground_decoration yes
98 animated_texture yes
99 cursor_a {option:u8,cursor:u16@cursor}
100 cursor_b {option:u8,cursor:u16@cursor}
101 unknown_101 u8
102 map_scene u16
103 occludes_2 no
104 sound_volume u8
105 map_scene_flipped yes
106 animations [v16]{animation:v32@animation,weight:u8}
107 map_icon u16
108 unknown_108 yes
109 unknown_109 yes
110 unknown_110 yes
111 unknown_111 yes
113 unknown_113 u8
150 members_option_1 str
151 members_option_2 str
152 members_option_3 str
153 members_option_4 str
154 members_option_5 str
160 quests [v16]u16@quest
162 unknown_162 i32
163 tint {hue:i8,saturation:i8,lightness:i8,strength:i8}
164 unknown_164 i16
165 unknown_165 i16
166 unknown_166 u16
167 floor_thickness u16
168 unknown_168 yes
169 unknown_169 yes
170 unknown_170 v16
171 unknown_171 v16
173 sound_pitch {min:u16,max:u16}
177 recolourable yes
178 unknown_178 u8
186 unknown_186 u8
188 unknown_188 yes
189 unknown_189 yes
190 cursor_1 u16@cursor
191 cursor_2 u16@cursor
192 cursor_3 u16@cursor
193 cursor_4 u16@cursor
194 cursor_5 u16@cursor
195 cursor_6 u16@cursor
196 unknown_196 u8
197 unknown_197 u8
198 unknown_198 yes
199 unknown_199 yes
200 unknown_200 yes
201 click_box {x1:vi16,y1:vi16,z1:vi16,x2:vi16,y2:vi16,z2:vi16}
202 unknown_202 u8
203 unknown_203 yes
204 particles [u8]hex27
206 lights {bytes:u16,lights:[v16]hex37}
207 variants {varbit:u24@varbit,varp:u16@varp,objects:[v16]v32@object,default:v32@object}
208 variants_2 {varbit:u24@varbit,varp:u16@varp,fallback:v32@object,objects:[v16]v32@object,default:v32@object}
209 customisation morph
249 params params";

const ENUM: &str = "
1 key_type_old u8
2 value_type_old u8
3 default_text str
4 default_number i32
5 text_values [u16]{key:i32,value:str}
6 number_values [u16]{key:i32,value:i32}
7 text_list {size:u16,values:[u16]{key:u16,value:str}}
8 number_list {size:u16,values:[u16]{key:u16,value:i32}}
101 key_type v16
102 value_type v16
131 unknown_131 yes
209 unknown_209 yes";

const STRUCT: &str = "249 params params";

const PARAM: &str = "
4 unknown_4 yes
101 type {type:v16,storage:u8,default?storage=2:i32,default_text?storage=5:str}";

const QUEST: &str = "
1 name pstr
2 list_name pstr
3 varps [u8]{varp:u16@varp,start:i32,end:i32}
4 varbits_old [u8]{varbit:u16@varbit,start:i32,end:i32}
5 part_of u16@quest
6 kind u8
7 difficulty u8
8 members yes
9 quest_points u8
10 path [u8]i32@position
12 start_position i32@position
13 required_quests [u8]u16@quest
14 required_skills [u8]{skill:u8@skill,level:u8}
15 required_quest_points u16
17 sprite v32@sprite
22 varbits [u8]{varbit:u24@varbit,start:i32,end:i32}
249 params params";

const ACHIEVEMENT: &str = "
1 name pstr
2 description {kinds:u8,a?kinds&1:u8,text?kinds&1:pstr,b?kinds&2:u8,ironman?kinds&2:pstr,c2?kinds&4:u8,group_of_2?kinds&4:pstr,c3?kinds&4:u8,group_of_3?kinds&4:pstr,c4?kinds&4:u8,group_of_4?kinds&4:pstr,c5?kinds&4:u8,group_of_5?kinds&4:pstr}
3 category u16@category
4 sprite v32@sprite
5 runescore u8
6 unknown_6 u16
7 reward pstr
8 required_skills [v16]{ironman:u8,level:u8,text:pstr,a:u8,b:u8,skill:u8@skill}
9 varbits_a_old [v16]{type:u8,value:v32,name:pstr,step:u8,varbit:u16@varbit}
10 varbits_b_old [v16]{type:u8,value:v32,name:pstr,step:u8,varbit:u16@varbit}
11 previous [v16]u24@achievement
12 skills_2 [v16]{a:u8,level:u8,name:pstr,b:u8,skill:u16@skill}
13 requirements_a [v16]{a:u8,value:v32,name:pstr,varbits:[v16]u16@varbit}
14 requirements_b [v16]{a:u8,value:v32,name:pstr,varbits:[v16]u16@varbit}
15 sub_achievements [v16]{a:u8,achievement:u16@achievement}
16 subcategory u16@category
17 removed yes
18 hidden u8
19 free_to_play yes
20 required_quests [v16]u24@quest
21 quests [v16]u24@quest
23 progress_a [v16]{type:u8,varbit:u16@varbit,step:u8,name?type=0:pstr,requirement?type=1:u16,bit:u8}
25 progress_b [v16]{type:u8,varbit:u16@varbit,value:u8,name?type=0:pstr,requirement?type=1:u16,bit:u8}
26 database_row u16
27 unknown_27 yes
28 skill_counts [v16]u8
29 unknown_29 u8
30 requirement_counts [v16]v16
31 unknown_31 u8
32 unknown_32 u24
33 varbits [v16]{type:u8,value:v32,name:pstr,step:u8,varbit:u24@varbit}
35 requirements [v16]{a:u8,value:v32,name:pstr,varbits:[v16]u24@varbit}
36 progress [v16]{type:u8,varbit:u24@varbit,value:u8,name?type=0:pstr,requirement?type=1:u16,bit:u8}";

const EFFECT: &str = "
1 model v32@model
2 animation v32@animation
4 scale_xz u16
5 scale_y u16
6 rotation u16
7 ambient u8
8 contrast u8
10 unknown_10 yes
40 recolour [u8]{from:u16@colour,to:u16@colour}
41 retexture [u8]{from:u16@material,to:u16@material}
44 recolour_slots u16
46 unknown_46 yes";

macro_rules! schemas {
    ($($f:ident $t:ident)*) => { $(pub fn $f() -> &'static Schema {
        static S: OnceLock<Schema> = OnceLock::new();
        S.get_or_init(|| Schema::parse($t))
    })* };
}
schemas! { item ITEM animset ANIMSET npc NPC object OBJECT enums ENUM structs STRUCT param PARAM quest QUEST
achievement ACHIEVEMENT effect EFFECT }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decodes_every_kind_of_field() {
        let mut d = vec![2];
        d.extend(b"Bucket\0\x01\x80\x01\x23\x45\x0b\x0c\0\0\0\x02\xf9\x02\x01\0\0\x05hi\0\0\0\0\x09\xff\xff\xff\xff\0");
        let v = Value::Object(item().decode(&d).unwrap());
        assert_eq!(v, json!({"name":"Bucket","model":0x12345,"stackable":true,"value":2,"params":{"5":"hi","9":-1}}));
        assert_eq!(item().field_ty("model").unwrap().target(), Some("model"));
        assert!(item().decode(&[17, 0]).is_err());
        assert!(item().decode(&[2, 65]).is_err());
        for s in [npc(), object(), enums(), structs(), param(), quest(), achievement(), effect(), animset()] {
            assert!(s.decode(&[0]).unwrap().is_empty());
        }
    }
}
