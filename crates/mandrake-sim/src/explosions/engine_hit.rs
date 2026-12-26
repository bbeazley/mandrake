use super::*;

impl crate::engine_rng::EngineWorld {
    pub(super) fn object_hit_engine(
        &mut self,
        rng: &mut crate::engine_rng::EngineRng,
        victim: EngineVictim,
        hit: &ObjectHit,
    ) -> Result<Option<Option<FourCC>>, Unmodelled> {
        let damage = hit.damage;
        let mut amount = i32::from(damage.damage_lower_bound as u16);
        if damage.damage_delta > 0 {
            amount += ((u32::from(rng.draw(hit.site)) * damage.damage_delta as u32) >> 16) as i32;
        }
        let mut amount = i32::from(amount as i16);
        if let Some(f) = hit.info.map(|i| f32::from_bits(i.factor_bits))
            && amount != 0
            && f != 0.0
            && self.formation_globals.gameplay_version > game_options::GAMEPLAY_1_3
        {
            let v = amount as f32 * f;
            amount = if v.abs() < 2_147_483_648.0 {
                i32::from(v as i32 as i16)
            } else {
                0
            };
        }
        let mut scale = hit.scale;
        if damage.flags & 1 != 0 {
            let Some(info) = hit.info else {
                return Err(Unmodelled::new(
                    draw_site::EXPLOSION_VELOCITY_SCALE,
                    "explosion scaled by the velocity, no info",
                ));
            };
            scale = velocity_scale(info.velocity, scale);
        }
        let amount = i32::from(((amount * i32::from(scale)) >> 8) as i16);
        let magnitude = if damage.flags & 0x1000 != 0 {
            0
        } else {
            i32::from(((i32::from(damage.word_0e) * amount) >> 12) as i16).min(0x100)
        };
        let (definition, owner, point, info) = (hit.definition, hit.owner, hit.point, hit.info);
        let impulse = ProjectileImpulse {
            damage: &damage,
            info,
            amount,
            magnitude,
            point,
        };
        match victim {
            EngineVictim::Scenery(i) => self.scenery_object_hit_engine(rng, i, &impulse),
            EngineVictim::Flight(_) | EngineVictim::Dormant(_) | EngineVictim::Marker(_) => {
                self.accelerate_projectile_object_engine(rng, victim, &impulse)?;
                Ok(None)
            }
            EngineVictim::Monster(i, _) => {
                if damage.flags & 0x100 != 0 {
                    return Ok(None);
                }
                let info = info.unwrap_or(ExplosionInfo {
                    unit: crate::statistics::UnitRef::NONE,
                    attacker: -1,
                    attacker_id: 0,
                    velocity: [0; 3],
                    flags: 0,
                    mana: 0,
                    factor_bits: 0,
                    source: None,
                });
                let mut h = crate::engine_damage::DamageInfo::new(
                    info.unit,
                    info.attacker,
                    info.attacker_id,
                );
                h.point = point;
                h.velocity = info.velocity;
                h.flags = info.flags;
                h.mana = info.mana;
                h.factor = f32::from_bits(info.factor_bits);
                h.scale = scale;
                h.amount = amount as i16;
                h.magnitude = magnitude as i16;
                self.engine_hit_monster(rng, i, definition, owner, &damage, h)
            }
        }
    }

    pub(super) fn scenery_object_hit_engine(
        &mut self,
        rng: &mut crate::engine_rng::EngineRng,
        i: usize,
        impulse: &ProjectileImpulse<'_>,
    ) -> Result<Option<Option<FourCC>>, Unmodelled> {
        let kind = self.scenery[i].object.kind;
        match kind {
            1 => Ok(self
                .accelerate_scenery_engine(
                    rng,
                    i,
                    impulse.damage,
                    impulse.amount,
                    impulse.magnitude,
                    impulse.point,
                )?
                .map(Some)),
            4 => {
                self.accelerate_projectile_engine(rng, EngineVictim::Scenery(i), impulse)?;
                Ok(None)
            }
            crate::flags::OBJECT_KIND_FLAG => {
                let flag_kind = self
                    .flag_data
                    .flag(self.scenery[i].object.owner)
                    .map_or(0, |f| f.kind);
                if flag_kind == 1 {
                    self.scenery[i].object.kind = 4;
                    self.accelerate_projectile_engine(rng, EngineVictim::Scenery(i), impulse)?;
                }
                Ok(None)
            }
            _ => Ok(None),
        }
    }

    pub(super) fn scenery_snapshot_engine(
        &self,
        i: usize,
    ) -> Option<crate::projectile_groups::ObjectSnapshot> {
        let sc = &self.scenery[i];
        let o = &sc.object;
        let (radius, bottom, top) = o.bounds(self.collections.get(&o.collection)?)?;
        Some(crate::projectile_groups::ObjectSnapshot {
            index: o.index,
            position: [sc.position.0, sc.position.1, o.z],
            velocity: o.velocity,
            facing: sc.facing,
            elevation: 0,
            radius,
            bottom,
            top,
            kind: o.kind,
            owner: o.owner,
            collection: o.collection,
            sequence: o.sequence,
            frame: o.frame,
            view: o.view,
            shading: o.permutation,
            shading_slot: o.shading_slot,
            core: o.core,
            colour_row: o.colour_row,
        })
    }

    pub(super) fn scenery_group_engine(
        &mut self,
        rng: &mut crate::engine_rng::EngineRng,
        i: usize,
        group: Option<FourCC>,
        magnitude: i32,
        point: [i32; 3],
    ) -> Result<Option<FourCC>, Unmodelled> {
        let Some(group) = group else {
            return Ok(None);
        };
        let src = self.scenery_snapshot_engine(i).ok_or_else(|| {
            Unmodelled::new(
                draw_site::SCENERY_GROUP_NO_SHAPE,
                "a scenery's group without its shape",
            )
        })?;
        let desc = crate::projectile_groups::GroupDescriptor {
            flags: 0,
            group,
            shading_object: src.index,
            object: src.index,
            owner: -1,
            point,
            magnitude,
            velocity: [0; 3],
        };
        let mut w = crate::projectile_groups::EngineSpawn {
            world: self,
            rng,
            source: Some(src),
            host: None,
        };
        crate::projectile_groups::new_projectile_group(&mut w, &desc)?;
        Ok(Some(group))
    }

    pub(super) fn scenery_model_frame_engine(
        &mut self,
        i: usize,
        destroyed: bool,
    ) -> Result<(), Unmodelled> {
        let sc = &self.scenery[i];
        let (px, py) = sc.position;
        let Some(model) = self.model_index_of_cell(px, py) else {
            return Ok(());
        };
        let animation = self
            .models
            .get(model as usize)
            .ok_or_else(|| {
                Unmodelled::new(
                    draw_site::SCENERY_MODEL_NO_RECORD,
                    format!("model {model} without its record"),
                )
            })?
            .animation;
        if animation == -1 {
            return Ok(());
        }
        let k = animation as usize;
        let a = self.model_animations.animations.get(k).ok_or_else(|| {
            Unmodelled::new(
                draw_site::SCENERY_MODEL_ANIMATION_MISSING,
                format!("model animation {animation} not loaded"),
            )
        })?;
        let last = a.definition.tag.frame_count() as i32 - 1;
        let frame = if destroyed {
            last
        } else {
            let (vitality, max) = (sc.object.vitality as i16, sc.object.max_vitality as i16);
            let f = if max == 0 {
                0xff
            } else {
                i32::from((0xff - (i32::from(vitality) << 8) / i32::from(max)) as i16)
            };
            last.wrapping_mul(f) >> 8
        };
        if a.playback.frame as i32 == i32::from(frame as i16) {
            return Ok(());
        }
        if !(0..=last).contains(&frame) {
            return Err(Unmodelled::new(
                draw_site::SCENERY_MODEL_FRAME_OUTSIDE,
                format!("model animation {animation}: frame {frame} of {}", last + 1),
            ));
        }
        let mut animations = std::mem::take(&mut self.model_animations);
        let r = animations.jump(k, frame as usize, self);
        self.model_animations = animations;
        r?;
        let ground =
            i32::from(self.mesh_height(px, py, mandrake_tag::MeshHeightMode::Surface) as i16);
        let (a, b) = ([px, py, 0x1000], [px, py, ground]);
        let m = self.models.get(model as usize).ok_or_else(|| {
            Unmodelled::new(
                draw_site::SCENERY_MODEL_NO_RECORD_2,
                format!("model {model} without its record"),
            )
        })?;
        let point = mandrake_tag::model_hit::object_hit_model_index(
            &m.placement,
            &m.geometry,
            a,
            b,
            mandrake_tag::model_hit::SurfaceTest::Gameplay,
            0,
        )
        .map_or(b, |h| h.point);
        if (point[0] >> 9, point[1] >> 9) != (px >> 9, py >> 9) {
            return Err(Unmodelled::new(
                draw_site::SCENERY_MODEL_OTHER_CELL,
                format!("scenery {i} put on model {model} in another cell: {point:?}"),
            ));
        }
        let sc = &mut self.scenery[i];
        sc.position = (point[0], point[1]);
        sc.object.z = point[2];
        let index = sc.object.index;
        self.scenery_moved
            .push((index, point[0], point[1], point[2]));
        Ok(())
    }

    pub(super) fn scenery_model_effect_engine(
        &mut self,
        rng: &mut crate::engine_rng::EngineRng,
        i: usize,
        def: &SceneryDamage,
    ) -> Result<(), Unmodelled> {
        let (px, py) = self.scenery[i].position;
        let Some(model) = self.model_index_of_cell(px, py) else {
            return Ok(());
        };
        let m = self.models.get(model as usize).ok_or_else(|| {
            Unmodelled::new(
                draw_site::SCENERY_MODEL_EFFECT_NO_RECORD,
                format!("model {model} without its record"),
            )
        })?;
        let permutation = scenery_effect_permutation(
            def.model_permutation,
            m.permutation,
            m.shape.permutation_count,
        );
        let d = crate::model_effects::ModelEffectDescriptor {
            flags: crate::model_effects::PERMUTATION_ONLY,
            duration: 0,
            new_permutation: -1,
            permutation: i32::from(permutation),
            material: 0,
            ..Default::default()
        };
        crate::model_effects::new_model_effect(self, model, -1, &d, rng)?;
        Ok(())
    }

    pub(super) fn start_cell_model_animation_engine(&mut self, i: usize) -> Result<(), Unmodelled> {
        let (px, py) = self.scenery[i].position;
        let Some(model) = self.model_index_of_cell(px, py) else {
            return Ok(());
        };
        let animation = self
            .models
            .get(model as usize)
            .ok_or_else(|| {
                Unmodelled::new(
                    draw_site::CELL_MODEL_ANIMATION_NO_RECORD,
                    format!("model {model} without its record"),
                )
            })?
            .animation;
        if animation == -1 {
            return Ok(());
        }
        let a = self
            .model_animations
            .animations
            .get_mut(animation as usize)
            .ok_or_else(|| {
                Unmodelled::new(
                    draw_site::MODEL_ANIMATION_NOT_LOADED,
                    format!("model animation {animation} not loaded"),
                )
            })?;
        a.playback.active = true;
        Ok(())
    }

    pub(super) fn accelerate_scenery_engine(
        &mut self,
        rng: &mut crate::engine_rng::EngineRng,
        i: usize,
        damage: &DamageDefinition,
        amount: i32,
        magnitude: i32,
        point: [i32; 3],
    ) -> Result<Option<FourCC>, Unmodelled> {
        if matches!(damage.damage_type, 2 | 3 | 11) {
            return Ok(None);
        }
        let sc = &self.scenery[i];
        let index = sc.object.index;
        let Some(def) = self.scenery_damage.get(&index).cloned() else {
            return Err(Unmodelled::new(
                draw_site::ACCELERATE_SCENERY_NO_DEFINITION,
                format!("scenery object {index} without its definition"),
            ));
        };
        let (vitality, max_vitality) = (sc.object.vitality, sc.object.max_vitality);
        let hit = damage_scenery_object(&def, damage, amount, vitality, max_vitality, &mut || {
            rng.draw(draw_site::DAMAGE_MONSTER_OBJECT_CHANCE)
        });
        let o = &mut self.scenery[i].object;
        o.vitality = hit.vitality;
        o.max_vitality = hit.max_vitality;
        if !hit.destroyed {
            if hit.resisted {
                return Ok(None);
            }
            if def.flags & 0x100 != 0 {
                self.scenery_model_frame_engine(i, false)?;
            }
            return self.scenery_group_engine(rng, i, def.damaged_group, magnitude, point);
        }
        if def.flags & 0x100 != 0 {
            self.scenery_model_frame_engine(i, true)?;
        }
        if def.flags & 0x200 != 0 {
            self.start_cell_model_animation_engine(i)?;
        }
        if let Some(c) = self.scenery_snapshot_engine(i) {
            let to = [
                c.position[0],
                c.position[1],
                c.position[2] + ((i32::from(c.bottom) + i32::from(c.top)) >> 1),
            ];
            let v = crate::projectile_groups::line_segment_to_vector(point, to, magnitude);
            let o = &mut self.scenery[i].object;
            for (a, b) in o.velocity.iter_mut().zip(v) {
                *a = a.wrapping_add(b);
            }
        }
        if def.flags & 0x20 != 0 {
            self.scenery_model_effect_engine(rng, i, &def)?;
        }
        if def.destroyed_sequence != -1 {
            let headers = self
                .collections
                .get(&self.scenery[i].object.collection)
                .cloned()
                .unwrap_or_default();
            let o = &mut self.scenery[i].object;
            crate::engine_rng::set_object_shape(
                o,
                &headers,
                i32::from(def.destroyed_sequence),
                0x100,
                0xf,
                rng,
            )?;
            o.flags &= !0x400;
            o.kind = 0;
            self.scenery_taken.push(index);
            return self.scenery_group_engine(rng, i, def.destroyed_group, magnitude, point);
        }
        let group = self.scenery_group_engine(rng, i, def.destroyed_group, magnitude, point)?;
        let radius = scenery_mark_radius(self, i, def.largest_scale);
        let (x, y) = self.scenery[i].position;
        self.scenery[i].deleted = true;
        self.free_objects.insert(index);
        self.scenery_taken.push(index);
        if def.flags & 0x80 != 0 {
            let ((x0, x1), (y0, y1)) = self.cells.unmark_scenery(x, y, radius);
            let marks: Vec<(i32, i32, i16)> = (0..self.scenery.len())
                .filter(|&j| {
                    let sc = &self.scenery[j];
                    let (cx, cy) = (sc.position.0 >> 9, sc.position.1 >> 9);
                    !sc.deleted
                        && sc.object.kind == 1
                        && sc.scenery_flags & 0x80 != 0
                        && (x0..=x1).contains(&cx)
                        && (y0..=y1).contains(&cy)
                })
                .filter_map(|j| {
                    let d = self.scenery_damage.get(&self.scenery[j].object.index)?;
                    let r = scenery_mark_radius(self, j, d.largest_scale);
                    Some((self.scenery[j].position.0, self.scenery[j].position.1, r))
                })
                .collect();
            for (mx, my, mr) in marks {
                self.cells.mark_scenery(mx, my, mr);
            }
            self.cells_changed = true;
        }
        Ok(group)
    }

    pub(super) fn projectile_obje_engine(
        &self,
        definition: FourCC,
    ) -> Result<mandrake_tag::object::ObjectPhysics, Unmodelled> {
        self.catalog
            .flights
            .get(&definition)
            .map(|f| f.physics)
            .ok_or_else(|| {
                Unmodelled::new(
                    draw_site::PROJECTILE_OBJECT_MISSING,
                    format!("proj {definition} (or its obje) not loaded"),
                )
            })
    }

    pub(super) fn damage_projectile_object_engine(
        &mut self,
        rng: &mut crate::engine_rng::EngineRng,
        victim: EngineVictim,
        damage: &DamageDefinition,
        amount: i32,
    ) -> Result<bool, Unmodelled> {
        let (modifiers, threshold, vitality, max_vitality) = match victim {
            EngineVictim::Flight(obj_idx) => {
                let Some(p) = self
                    .projectile_records
                    .iter()
                    .find(|p| p.shape.as_ref().is_some_and(|o| o.index == obj_idx))
                else {
                    return Ok(false);
                };
                let s = p
                    .shape
                    .as_ref()
                    .map_or((0, 0), |s| (s.vitality, s.max_vitality));
                let d = self.projectile_obje_engine(p.definition)?;
                (d.damage_modifiers, d.damage_threshold, s.0, s.1)
            }
            EngineVictim::Dormant(obj_idx) => {
                let Some(d) = self
                    .dormant_objects
                    .iter()
                    .find(|d| d.object.index == obj_idx)
                else {
                    return Ok(false);
                };
                let ob = self.projectile_obje_engine(d.definition)?;
                (
                    ob.damage_modifiers,
                    ob.damage_threshold,
                    d.object.vitality,
                    d.object.max_vitality,
                )
            }
            EngineVictim::Marker(obj_idx) => {
                let Some(p) = self.projectiles.iter().find(|p| p.object.index == obj_idx) else {
                    return Ok(false);
                };
                let ob = self.projectile_obje_engine(p.definition)?;
                (
                    ob.damage_modifiers,
                    ob.damage_threshold,
                    p.object.vitality,
                    p.object.max_vitality,
                )
            }
            EngineVictim::Scenery(i) => {
                let o = &self.scenery[i].object;
                let (index, vitality, max_vitality) = (o.index, o.vitality, o.max_vitality);
                let Some(d) = self.scenery_damage.get(&index) else {
                    return Err(Unmodelled::new(
                        draw_site::PROJECTILE_OBJECT_MISSING,
                        "scenery without its definition",
                    ));
                };
                (d.modifiers, d.threshold, vitality, max_vitality)
            }
            EngineVictim::Monster(_, _) => return Ok(false),
        };
        let r = damage_plain_object(
            modifiers,
            threshold,
            damage,
            amount,
            vitality,
            max_vitality,
            &mut || rng.draw(draw_site::DAMAGE_MONSTER_OBJECT_CHANCE),
        );
        match victim {
            EngineVictim::Flight(obj_idx) => {
                let mut definition = None;
                if let Some(p) = self
                    .projectile_records
                    .iter_mut()
                    .find(|p| p.shape.as_ref().is_some_and(|o| o.index == obj_idx))
                {
                    definition = Some(p.definition);
                    if let Some(s) = p.shape.as_mut() {
                        s.vitality = r.vitality;
                        s.max_vitality = r.max_vitality;
                    }
                }
                let indestructible = definition
                    .and_then(|d| self.catalog.flights.get(&d))
                    .is_some_and(|f| f.flags & 0x2_0000 != 0);
                if indestructible {
                    if let Some(p) = self
                        .projectile_records
                        .iter_mut()
                        .find(|p| p.shape.as_ref().is_some_and(|o| o.index == obj_idx))
                    {
                        p.target_monster = -1;
                        p.target = None;
                    }
                    return Ok(false);
                }
            }
            EngineVictim::Dormant(obj_idx) => {
                if let Some(d) = self
                    .dormant_objects
                    .iter_mut()
                    .find(|d| d.object.index == obj_idx)
                {
                    d.object.vitality = r.vitality;
                    d.object.max_vitality = r.max_vitality;
                }
            }
            EngineVictim::Marker(obj_idx) => {
                if let Some(p) = self
                    .projectiles
                    .iter_mut()
                    .find(|p| p.object.index == obj_idx)
                {
                    p.object.vitality = r.vitality;
                    p.object.max_vitality = r.max_vitality;
                }
            }
            EngineVictim::Scenery(i) => {
                self.scenery[i].object.vitality = r.vitality;
                self.scenery[i].object.max_vitality = r.max_vitality;
            }
            EngineVictim::Monster(_, _) => {}
        }
        Ok(r.destroyed)
    }

    pub(super) fn wake_object_engine(
        &mut self,
        rng: &mut crate::engine_rng::EngineRng,
        victim: EngineVictim,
        unit: crate::statistics::UnitRef,
    ) -> Result<Option<i32>, Unmodelled> {
        let (definition, old, position, facing, elevation, record_36, flags_3d) = match victim {
            EngineVictim::Dormant(i) => {
                let Some(d) = self.dormant_objects.iter().find(|d| d.object.index == i) else {
                    return Ok(None);
                };
                (
                    d.definition,
                    d.object.clone(),
                    d.position,
                    d.facing,
                    d.elevation,
                    d.record_36,
                    d.flags_3d,
                )
            }
            EngineVictim::Scenery(i) => {
                let sc = &self.scenery[i];
                let Some(definition) = sc.projectile else {
                    return Err(Unmodelled::new(
                        draw_site::WAKE_SCENERY_NO_PROJECTILE,
                        "scenery of kind 4 without its proj",
                    ));
                };
                (
                    definition,
                    sc.object.clone(),
                    [sc.position.0, sc.position.1, sc.object.z],
                    sc.facing,
                    0,
                    0,
                    0,
                )
            }
            EngineVictim::Marker(i) => {
                let Some(p) = self.projectiles.iter().find(|p| p.object.index == i) else {
                    return Ok(None);
                };
                (
                    p.definition,
                    p.object.clone(),
                    [p.position.0, p.position.1, p.object.z],
                    p.facing,
                    p.elevation,
                    -1,
                    0,
                )
            }
            _ => return Ok(None),
        };
        let desc = crate::projectile_groups::ProjectileDescriptor {
            definition,
            flags: if old.shading_slot == 1 { 6 } else { 0 },
            position,
            velocity: old.velocity,
            facing,
            elevation,
            word_1c: 0x100,
            owner_monster: -1,
            parent: -1,
            owner_object: old.index,
            target: -1,
            target_point: [0; 3],
        };
        let source = crate::projectile_groups::ObjectSnapshot {
            index: old.index,
            position,
            velocity: old.velocity,
            facing,
            elevation,
            radius: 0,
            bottom: 0,
            top: 0,
            kind: 4,
            owner: old.owner,
            collection: old.collection,
            sequence: old.sequence,
            frame: old.frame,
            view: old.view,
            shading: old.permutation,
            shading_slot: old.shading_slot,
            core: old.core,
            colour_row: old.colour_row,
        };
        let made = crate::projectile_groups::new_projectile(
            &mut crate::projectile_groups::EngineSpawn {
                world: self,
                rng,
                source: Some(source),
                host: None,
            },
            &desc,
        )?;
        let Some(record) = made else {
            return Ok(None);
        };
        match victim {
            EngineVictim::Dormant(i) => self.dormant_objects.retain(|d| d.object.index != i),
            EngineVictim::Marker(i) => self.projectiles.retain(|p| p.object.index != i),
            EngineVictim::Scenery(i) => {
                self.scenery[i].deleted = true;
                self.scenery_taken.push(old.index);
            }
            _ => {}
        }
        let link = self.next_cell_link();
        if self.area_scans > 0 {
            self.relinked.push((old.index, link));
        }
        let mut freed = None;
        if let Some(p) = self
            .projectile_records
            .iter_mut()
            .find(|p| p.index == record)
        {
            p.record_0a = unit;
            p.record_36 = record_36;
            p.record_flags |= u16::from(flags_3d & 0xe0);
            p.woken = true;
            p.cell_link = link;
            if let Some(s) = p.shape.as_mut() {
                s.flags |= old.flags & 0x410_0400;
                freed = Some(s.index);
                s.index = old.index;
                s.identifier = old.identifier;
            }
        }
        if let Some(f) = freed {
            self.free_objects.insert(f);
        }
        Ok(Some(record))
    }

    pub(super) fn accelerate_projectile_object_engine(
        &mut self,
        rng: &mut crate::engine_rng::EngineRng,
        victim: EngineVictim,
        impulse: &ProjectileImpulse<'_>,
    ) -> Result<(), Unmodelled> {
        if let EngineVictim::Dormant(index) = victim
            && let Some(d) = self.dormant_objects.iter_mut().find(|d| {
                d.object.index == index && d.object.kind == crate::flags::OBJECT_KIND_FLAG
            })
        {
            let flag_kind = self.flag_data.flag(d.object.owner).map_or(0, |f| f.kind);
            if flag_kind != 1 {
                return Ok(());
            }
            d.object.kind = 4;
        }
        self.accelerate_projectile_engine(rng, victim, impulse)
    }

    pub(super) fn accelerate_projectile_engine(
        &mut self,
        rng: &mut crate::engine_rng::EngineRng,
        victim: EngineVictim,
        impulse: &ProjectileImpulse<'_>,
    ) -> Result<(), Unmodelled> {
        let ProjectileImpulse {
            damage,
            info,
            amount,
            magnitude,
            point,
        } = *impulse;
        if damage.damage_type == 3 {
            return Ok(());
        }
        let unit = info.map_or(crate::statistics::UnitRef::NONE, |n| n.unit);
        let record_of = |w: &mut Self,
                         rng: &mut crate::engine_rng::EngineRng|
         -> Result<Option<i32>, Unmodelled> {
            match victim {
                EngineVictim::Flight(obj_idx) => Ok(w
                    .projectile_records
                    .iter()
                    .find(|p| p.shape.as_ref().is_some_and(|o| o.index == obj_idx))
                    .map(|p| p.index)),
                _ => w.wake_object_engine(rng, victim, unit),
            }
        };
        let flagged = |w: &Self, r: i32| {
            w.projectile_records
                .iter()
                .find(|p| p.index == r)
                .is_none_or(|p| p.record_flags & 1 != 0)
        };
        if damage.flags & 0x1000 != 0 {
            if !self.damage_projectile_object_engine(rng, victim, damage, amount)? {
                return Ok(());
            }
            let Some(r) = record_of(self, rng)? else {
                return Ok(());
            };
            if flagged(self, r) {
                return Ok(());
            }
            return crate::projectile_groups::detonate_engine_record_at(
                self,
                rng,
                r,
                Some((point, 0)),
            );
        }
        if magnitude == 0 {
            return Ok(());
        }
        let Some(r) = record_of(self, rng)? else {
            return Ok(());
        };
        if flagged(self, r) {
            return Ok(());
        }
        let Some(p) = self.projectile_records.iter().find(|p| p.index == r) else {
            return Ok(());
        };
        let (obj_idx, definition) = (p.shape.as_ref().map(|s| s.index), p.definition);
        let obje = self.projectile_obje_engine(definition)?;
        if obje.flags & 0x80 == 0
            && let Some(p) = self.projectile_records.iter_mut().find(|p| p.index == r)
        {
            let from = [p.object.x, p.object.y, p.object.z];
            let v = crate::projectile_groups::line_segment_to_vector(
                from,
                [point[0], point[1], point[2] - 0x80],
                magnitude,
            );
            p.object.vx = p.object.vx.wrapping_add(v[0]);
            p.object.vy = p.object.vy.wrapping_add(v[1]);
            p.object.vz = p.object.vz.wrapping_add(v[2]);
            if p.object.shape_flags & crate::projectiles::OBJECT_AT_REST != 0 && p.object.vz < 0 {
                p.object.vz = p.object.vz.wrapping_neg();
            }
            p.object.shape_flags &= !0x110;
            if let Some(s) = p.shape.as_mut() {
                s.flags &= !0x110;
            }
        }
        let destroyed = match obj_idx {
            Some(idx) => self.damage_projectile_object_engine(
                rng,
                EngineVictim::Flight(idx),
                damage,
                amount,
            )?,
            None => false,
        };
        let shatter = self.catalog.projectiles.get(&definition).map(|d| {
            (
                d.raw.get(0xdf) == Some(&1),
                d.word(0x64),
                d.word(0x66) as u16,
            )
        });
        let shatters = !destroyed
            && shatter.is_some_and(|(flag, limit, _)| flag && magnitude > i32::from(limit))
            && {
                let threshold = shatter.map_or(0, |(_, _, t)| t);
                rng.sites.add(crate::projectiles::FREQUENCY_DRAW_SITE, 1);
                crate::engine_rng::log_draw(crate::projectiles::FREQUENCY_DRAW_SITE, rng.rng.state);
                crate::combat::frequency_corrected(rng.rng, threshold, 0x6b8)
            };
        if destroyed || shatters {
            return crate::projectile_groups::detonate_engine_record_at(
                self,
                rng,
                r,
                Some((point, magnitude)),
            );
        }
        Ok(())
    }
}
