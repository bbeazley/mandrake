use super::*;

impl MapActions {
    pub(super) fn model_effect(
        &mut self,
        i: usize,
        ctx: &mut MapActionContext,
    ) -> Result<u32, Unmodelled> {
        use crate::model_effects::{self as fx, ModelEffectDescriptor};
        let short = |s: &Self, name: &[u8; 4], kind: i16| s.long(i, name, kind).map(|v| v as i16);
        let anims = &ctx.world.model_animations;
        let animation_model = |id: i16| {
            anims
                .indexes(&[i32::from(id)])
                .first()
                .map(|&k| anims.animations[k].model)
        };
        let model = match short(self, b"mode", 0x10) {
            Some(id) => {
                let m = ctx.world.model_identifier_to_model_index(id);
                short(self, b"anim", TYPE_MODEL_ANIMATION)
                    .and_then(animation_model)
                    .unwrap_or(m)
            }
            None => match short(self, b"anim", TYPE_MODEL_ANIMATION).and_then(animation_model) {
                Some(m) => m,
                None => return Ok(0),
            },
        };
        if model == -1 {
            return Ok(0);
        }
        let mut d = ModelEffectDescriptor::default();
        if let Some(v) = self.long(i, b"dura", TYPE_FIXED) {
            let t = v.wrapping_mul(0x1e);
            let t = if t < 0 { t.wrapping_add(0xffff) } else { t };
            d.duration = ((t as u32) >> 16) as i16;
        }
        if let Some(v) = short(self, b"dyaw", 4) {
            d.yaw = v;
        }
        if let Some(v) = short(self, b"dpit", 4) {
            d.pitch = v;
        }
        if let Some(v) = self.long(i, b"newp", TYPE_INTEGER) {
            d.new_permutation = v;
        }
        if let Some(v) = self.long(i, b"perm", TYPE_INTEGER) {
            d.permutation = v;
        }
        for (name, flag) in [
            (b"fain", fx::FADE_IN),
            (b"faou", fx::FADE_OUT),
            (b"dele", fx::DELETE),
            (b"peon", fx::PERMUTATION_ONLY),
        ] {
            if self.flag(i, name) {
                d.flags |= flag;
            }
        }
        if let Some(material) = self.long(i, b"mate", TYPE_INTEGER)
            && let Some(v) = self.long(i, b"mafi", TYPE_FIXED)
        {
            d.material_final = !(v.clamp(0, 0xffff) as u16);
            d.material = material;
        }
        if let Some(v) = self.long(i, b"insc", TYPE_FIXED) {
            let t = v.wrapping_shl(9);
            let t = if t < 0 { t.wrapping_add(0xffff) } else { t };
            d.flags |= fx::SCALE;
            d.scale = [(t >> 16) as i16; 2];
        }
        if let Some(p) = self.long(i, b"proj", TAG_NAME) {
            d.projectile = p as u32;
            if let Some(origin) = self.indexed_point3d(i, b"orig", 0) {
                d.flags |= fx::PROJECTILE;
                d.origin = origin;
            }
        }
        let identifier = i32::from(self.actions[i].identifier as i16);
        let r = fx::new_model_effect(ctx.world, model, identifier, &d, ctx.rng)?;
        if r.error
            && let Some(j) = self.index_of(identifier)
        {
            self.error(j, ctx)?;
        }
        Ok(0)
    }

    pub(super) fn endgame_action(
        &self,
        i: usize,
        ctx: &mut MapActionContext,
    ) -> Result<u32, Unmodelled> {
        let game = &mut ctx.world.game;
        if game.winner == 0 {
            return Ok(0);
        }
        let light = self.flag(i, b"ligh");
        game.winner = i16::from(!light);
        ctx.world.force_statistics_update(ctx.time, Some(ctx.rng));
        let game = &mut ctx.world.game;
        game.end_game(0, ctx.time, &mut ctx.world.game_options)?;
        if light {
            game.end_code = if self.flag(i, b"fail") { 2 } else { 1 };
        }
        self.no_celebration(i, ctx);
        Ok(0)
    }

    pub(super) fn custom_endgame_action(
        &self,
        i: usize,
        ctx: &mut MapActionContext,
    ) -> Result<u32, Unmodelled> {
        let game = &mut ctx.world.game;
        if game.end_code != 0 {
            return Ok(0);
        }
        if let Some(team) = self.long(i, b"team", TYPE_INTEGER) {
            game.winner = team as i16;
        }
        if self.flag(i, b"susp") {
            game.suspend_end_game(true);
            return Ok(0);
        }
        game.suspend_end_game(false);
        ctx.world.force_statistics_update(ctx.time, Some(ctx.rng));
        let game = &mut ctx.world.game;
        game.end_game(0, ctx.time, &mut ctx.world.game_options)?;
        self.no_celebration(i, ctx);
        Ok(0)
    }

    pub(super) fn no_celebration(&self, i: usize, ctx: &mut MapActionContext) {
        if !self.flag(i, b"noce") {
            return;
        }
        let winner = ctx.world.game.winner;
        for m in &mut ctx.world.monsters {
            if m.identifier != 0 && m.team == winner {
                m.flags |= 0x200_0000;
            }
        }
    }

    pub(super) fn local_group_action(&mut self, i: usize, ctx: &MapActionContext) {
        if !self.local_proc_runs(i, ctx) {
            return;
        }
        let action = LocalGroupAction {
            groups: self
                .combined(i, b"grou", 0x13, 0x180)
                .into_iter()
                .map(|id| id as i16)
                .collect(),
            on: self.flag(i, b"__on"),
            off: self.flag(i, b"_off"),
            opacity: self.indexed(i, b"opac", 8, 0),
        };
        if self.local_group_actions.len() >= LOCAL_GROUP_ACTIONS_KEPT {
            self.local_group_actions.remove(0);
        }
        self.local_group_actions.push(action);
        self.local_group_actions_total += 1;
    }

    pub(super) fn fade_action(&mut self, i: usize, ctx: &mut MapActionContext) -> u32 {
        if !self.local_proc_runs(i, ctx) {
            return 0;
        }
        let Some(duration) = self.indexed(i, b"dura", TYPE_INTEGER, 0) else {
            return 0;
        };
        let color = match (
            self.indexed(i, b"colr", TYPE_INTEGER, 0),
            self.indexed(i, b"colr", TYPE_INTEGER, 1),
            self.indexed(i, b"colr", TYPE_INTEGER, 2),
        ) {
            (Some(r), Some(g), Some(b)) => [
                r.clamp(0, 0xffff) as u16,
                g.clamp(0, 0xffff) as u16,
                b.clamp(0, 0xffff) as u16,
            ],
            _ => [0, 0, 0],
        };
        let start = self
            .indexed(i, b"durs", TYPE_INTEGER, 0)
            .unwrap_or(duration);
        ctx.world.ingame_fade.set(color, duration, start);
        2
    }

    pub(crate) fn local_proc_runs(&self, i: usize, ctx: &MapActionContext) -> bool {
        let w = &*ctx.world;
        if w.formation_globals.gameplay_version <= game_options::GAMEPLAY_1_7_2 {
            return true;
        }
        let listed = |name: &[u8; 4], v: i16| {
            self.find(i, 0, name, Some(TYPE_INTEGER))
                .map(|p| p.values.contains(&i32::from(v)))
        };
        listed(b"plyr", w.local_player)
            .or_else(|| listed(b"team", w.local_team()))
            .unwrap_or(true)
    }

    pub(super) fn sound_action(&mut self, i: usize, ctx: &MapActionContext) {
        if !self.local_proc_runs(i, ctx) {
            return;
        }
        let w = &*ctx.world;
        let Some(sound) = self.indexed(i, b"soun", TYPE_TAG, 0) else {
            return;
        };
        let raw = self.combined(i, b"subj", TYPE_MONSTERS, 0x190);
        let mut subjects = self.subjects(i, ctx, 0x190);
        let place = if subjects.is_empty() {
            raw.is_empty().then_some(SoundPlace::Flat)
        } else if (self.flag(i, b"ownr") || self.flag(i, b"team"))
            && w.formation_globals.gameplay_version > game_options::GAMEPLAY_1_5_1
        {
            let hit = if self.flag(i, b"team") {
                let team = w.local_team();
                team != -1 && subjects.iter().any(|&m| w.monsters[m].team == team)
            } else {
                let player = w.local_player;
                player != -1 && subjects.iter().any(|&m| w.monsters[m].owner == player)
            };
            hit.then_some(SoundPlace::Flat)
        } else {
            if !self.flag(i, b"over") {
                subjects.retain(|&m| w.monsters[m].flags & 0x0800_0000 == 0);
            }
            if subjects.is_empty() {
                raw.is_empty().then_some(SoundPlace::Flat)
            } else {
                Some(SoundPlace::NearestVisible(subjects))
            }
        };
        if let Some(place) = place {
            if self.sound_plays.len() >= SOUND_PLAYS_KEPT {
                self.sound_plays.remove(0);
            }
            self.sound_plays.push(SoundActionPlay {
                time: ctx.time,
                action: i,
                sound: sound as u32,
                place,
            });
        }
    }

    pub(super) fn particle_system_action(&self, i: usize, ctx: &mut MapActionContext) -> u32 {
        let swit = self.flag(i, b"swit");
        if swit && let Some(ps) = ctx.world.particles.as_mut() {
            ps.switch_states(ctx.rng);
        }
        match self.long(i, b"mult", TYPE_FIXED) {
            Some(m) => {
                if let Some(ps) = ctx.world.particles.as_mut() {
                    ps.set_multiplier((m >> 8) as i16);
                }
                2
            }
            None if swit => 2,
            None => 0,
        }
    }

    pub(super) fn mesh_cell(
        &mut self,
        i: usize,
        ctx: &mut MapActionContext,
    ) -> Result<u32, Unmodelled> {
        let pts = self.combined(i, b"pnts", TYPE_POINT, 0x40);
        if pts.is_empty() {
            return Ok(0);
        }
        let kill = self.indexed(i, b"kill", 0, 0).map(|b| b != 0);
        let terrain = self.indexed(i, b"teco", TYPE_INTEGER, 0);
        for p in pts.chunks(2) {
            let changed = ctx.world.cells.modify_cells(&[(p[0], p[1])], kill, terrain);
            for (x, y) in changed {
                ctx.world.cells_changed = true;
                crate::engine_rng::update_monster_impassability_for_cell(ctx.world, x, y);
            }
        }
        Ok(2)
    }

    pub fn model_animation(
        &mut self,
        i: usize,
        ctx: &mut MapActionContext,
        animations: &mut crate::model_animations::ModelAnimations,
    ) -> Result<u32, Unmodelled> {
        let subjects = self.combined(i, b"subj", TYPE_MODEL_ANIMATION, 0x20);
        let indexes = animations.indexes(&subjects);
        if indexes.is_empty() {
            return Ok(0);
        }
        let want_above = self.long(i, b"___>", TYPE_INTEGER);
        let want_below = self.long(i, b"___<", TYPE_INTEGER);
        let want_equal = self.long(i, b"___=", TYPE_INTEGER);
        let mut all_passed = true;
        for k in indexes {
            let frame = animations.animations[k].playback.frame as i32;
            let above = want_above.is_none_or(|v| frame > v);
            let below = want_below.is_none_or(|v| frame < v);
            let equal = want_equal.is_none_or(|v| frame == v);
            if !(above && below && equal) {
                all_passed = false;
                continue;
            }
            self.model_animation_effects(i, k, ctx, animations)?;
        }
        Ok(if all_passed { 2 } else { 0 })
    }

    pub(super) fn model_animation_effects(
        &mut self,
        i: usize,
        k: usize,
        ctx: &mut MapActionContext,
        animations: &mut crate::model_animations::ModelAnimations,
    ) -> Result<(), Unmodelled> {
        let last = animations.animations[k].definition.tag.frame_count() as i32 - 1;
        {
            let p = &mut animations.animations[k].playback;
            if self.flag(i, b"back") {
                p.ping_pong = true;
            }
            if self.flag(i, b"cycl") {
                p.looping = true;
            }
        }
        let mut sound = None;
        if self.flag(i, b"stfo") {
            let p = &mut animations.animations[k].playback;
            p.forward = true;
            p.active = true;
            if self.flag(i, b"rese") {
                animations.jump(k, 0, ctx.world)?;
            }
            if animations.animations[k].playback.frame == 0 {
                sound = Some(0);
            }
        }
        if self.flag(i, b"stba") {
            let p = &mut animations.animations[k].playback;
            p.forward = false;
            p.active = true;
            if self.flag(i, b"rese") {
                animations.jump(k, last.max(0) as usize, ctx.world)?;
            }
            if animations.animations[k].playback.frame as i32 == last {
                sound = Some(1);
            }
        }
        if self.flag(i, b"adva") {
            animations.advance(k, ctx.world)?;
        }
        if self.flag(i, b"stop") {
            animations.animations[k].playback.active = false;
        }
        if let Some(slot) = sound {
            animations.play_sound(k, slot);
        }
        Ok(())
    }
}
