// FoxBody — Yinyue's fox form for the web stage (PetStage owns the renderer,
// the scene and which form shows; this only loads and moves the fox).
//
// The model is a glTF with its own clips (no VRM humanoid). Left alone she
// stands and looks about, now and then sits down a while (with one fidget)
// and gets up again. A gesture (`gesture`, from her Express intents — each
// intent's `fox` clip in public/anim/actions.json) plays in its own posture:
// the "Fox_Sit_*" clips are seated, so she sits first; the rest stand, so she
// gets up first. Only in-place clips are named there — the others carry root
// motion and would walk her out of frame.

import * as THREE from 'three';
import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js';

const STAND = 'Fox_Idle';
const SIT_DOWN = 'Fox_Sit1';
const SITTING = 'Fox_Sit2_Idle';
const FIDGET = 'Fox_Sit_Idle_Break';
const STAND_UP = 'Fox_Sit3_StandUp';

/** A clip played sitting; every other gesture is played standing. */
const seated = (clip: string) => clip.startsWith('Fox_Sit_') || clip === SITTING;

/** A looping gesture (walk, run) runs this long, then she settles. */
export const LOOP_GESTURE_S = 3;

/** The stage's lights are set for the girl's toon shading; a lit (PBR) coat
 *  takes about half of them, so her fur is lifted to read white as in her art. */
const FUR_LIFT = 1.55;

type Phase = 'standing' | 'sitting_down' | 'sitting' | 'standing_up' | 'gesture';
type Posture = 'standing' | 'sitting' | 'moving';

const rand = (lo: number, hi: number) => lo + Math.random() * (hi - lo);

export class FoxBody {
  /** Scale and turn this (PetStage does); its origin is the ground under her. */
  readonly root = new THREE.Group();
  private mixer: THREE.AnimationMixer;
  private clips = new Map<string, THREE.AnimationClip>();
  private current: THREE.AnimationAction | null = null;
  private phase: Phase = 'standing';
  private phaseUntil = 0;
  private time = 0;
  /** A gesture asked for while she changes posture; that change's end plays it. */
  private waiting: { clip: string; loop: boolean } | null = null;
  private gestureSeated = false;
  private fidgeted = false;

  private model: THREE.Object3D;

  private constructor(model: THREE.Object3D, clips: THREE.AnimationClip[]) {
    this.model = model;
    for (const c of clips) this.clips.set(c.name, c);
    this.mixer = new THREE.AnimationMixer(model);
    this.mixer.addEventListener('finished', (e) => {
      // A clip faded out earlier may finish later: only the one playing counts.
      if ((e as unknown as { action?: THREE.AnimationAction }).action === this.current) this.onOneShotEnd();
    });
    model.traverse((o) => {
      o.frustumCulled = false; // skinned bounds are the bind pose, not hers
      const mats = (o as THREE.Mesh).material;
      for (const m of Array.isArray(mats) ? mats : mats ? [mats] : []) {
        if (m instanceof THREE.MeshStandardMaterial) m.color.multiplyScalar(FUR_LIFT);
      }
    });
  }

  /** A fox from a loaded model and its clips (tests build one without a file). */
  static from(model: THREE.Object3D, clips: THREE.AnimationClip[], height: number): FoxBody {
    const fox = new FoxBody(model, clips);
    fox.fit(height);
    return fox;
  }

  /** Load the model and stand it `height` tall on the origin, facing the camera. */
  static async load(url: string, height: number): Promise<FoxBody> {
    const gltf = await new GLTFLoader().loadAsync(url);
    return FoxBody.from(gltf.scene, gltf.animations, height);
  }

  /** Size her from the standing pose — her bind pose is a different shape. */
  private fit(height: number) {
    const fit = new THREE.Group();
    fit.add(this.model);
    this.root.add(fit);
    this.play(STAND, true, 0);
    this.mixer.update(0);
    this.root.updateMatrixWorld(true);
    const box = new THREE.Box3().setFromObject(this.model, true);
    const size = box.getSize(new THREE.Vector3());
    const center = box.getCenter(new THREE.Vector3());
    const s = height / Math.max(size.y, 1e-6);
    fit.scale.setScalar(s);
    fit.position.set(-center.x * s, -box.min.y * s, -center.z * s);
  }

  /** Back on her feet — each time she is shown again. */
  reset() {
    this.waiting = null;
    this.phase = 'standing';
    this.phaseUntil = this.time + rand(14, 24);
    this.play(STAND, true, 0);
  }

  /** Where she is now: the phase, for tests and the stage. */
  get state(): Phase {
    return this.phase;
  }

  /** The clip playing now. */
  get clip(): string | null {
    return this.current?.getClip().name ?? null;
  }

  /** Play one of her clips as a gesture, in its posture. Returns about how long
   *  it takes (s), the posture change included; 0 for a clip she does not have. */
  gesture(clip: string, loop = false): number {
    const c = this.clips.get(clip);
    if (!c) return 0;
    this.waiting = { clip, loop };
    const want: Posture = seated(clip) ? 'sitting' : 'standing';
    const now = this.posture();
    const length = loop ? LOOP_GESTURE_S : c.duration;
    if (now === want) {
      this.startWaiting();
      return length;
    }
    // Moving: the change under way ends by playing it (onOneShotEnd).
    if (now === 'standing') this.toPhase('sitting_down');
    else if (now === 'sitting') this.toPhase('standing_up');
    return length + this.durationOf(want === 'sitting' ? SIT_DOWN : STAND_UP);
  }

  update(dt: number) {
    this.time += dt;
    this.mixer.update(dt);
    if (this.time < this.phaseUntil) return;
    switch (this.phase) {
      case 'standing':
        this.toPhase('sitting_down');
        break;
      case 'sitting':
        if (this.fidgeted) this.toPhase('standing_up');
        else { this.fidgeted = true; this.waiting = { clip: FIDGET, loop: false }; this.startWaiting(); }
        break;
      case 'gesture': // a looping one has run its time
        this.toPhase(this.gestureSeated ? 'sitting' : 'standing');
        break;
    }
  }

  private posture(): Posture {
    if (this.phase === 'standing') return 'standing';
    if (this.phase === 'sitting') return 'sitting';
    if (this.phase === 'gesture') return this.gestureSeated ? 'sitting' : 'standing';
    return 'moving';
  }

  private durationOf(clip: string): number {
    return this.clips.get(clip)?.duration ?? 0;
  }

  private startWaiting() {
    const w = this.waiting;
    if (!w) return;
    this.waiting = null;
    this.phase = 'gesture';
    this.gestureSeated = seated(w.clip);
    this.phaseUntil = w.loop ? this.time + LOOP_GESTURE_S : Infinity; // a one-shot ends on its clip
    this.play(w.clip, w.loop);
  }

  private toPhase(p: Phase) {
    this.phase = p;
    switch (p) {
      case 'standing':
        this.phaseUntil = this.time + rand(14, 24);
        this.play(STAND, true);
        break;
      case 'sitting_down':
        this.fidgeted = false;
        this.phaseUntil = Infinity; // the clip's end moves her on
        this.play(SIT_DOWN, false);
        break;
      case 'sitting':
        this.phaseUntil = this.time + rand(6, 10);
        this.play(SITTING, true);
        break;
      case 'standing_up':
        this.phaseUntil = Infinity;
        this.play(STAND_UP, false);
        break;
    }
  }

  /** A one-shot clip ended: a waiting gesture plays once she is in its posture. */
  private onOneShotEnd() {
    const w = this.waiting;
    switch (this.phase) {
      case 'sitting_down':
        if (!w) this.toPhase('sitting');
        else if (seated(w.clip)) this.startWaiting();
        else this.toPhase('standing_up');
        break;
      case 'standing_up':
        if (!w) this.toPhase('standing');
        else if (!seated(w.clip)) this.startWaiting();
        else this.toPhase('sitting_down');
        break;
      case 'gesture':
        this.toPhase(this.gestureSeated ? 'sitting' : 'standing');
        break;
    }
  }

  private play(name: string, loop: boolean, fade = 0.35) {
    const clip = this.clips.get(name);
    if (!clip) return;
    const next = this.mixer.clipAction(clip);
    next.reset();
    next.loop = loop ? THREE.LoopRepeat : THREE.LoopOnce;
    next.clampWhenFinished = !loop;
    next.play();
    if (this.current && this.current !== next && fade > 0) next.crossFadeFrom(this.current, fade, false);
    else if (this.current && this.current !== next) this.current.stop();
    this.current = next;
  }

  dispose() {
    this.mixer.stopAllAction();
    this.mixer.uncacheRoot(this.model);
    this.root.traverse((o) => {
      const mesh = o as THREE.Mesh;
      mesh.geometry?.dispose();
      const mats = Array.isArray(mesh.material) ? mesh.material : mesh.material ? [mesh.material] : [];
      for (const m of mats) {
        for (const v of Object.values(m)) if (v instanceof THREE.Texture) v.dispose();
        m.dispose();
      }
    });
  }
}
