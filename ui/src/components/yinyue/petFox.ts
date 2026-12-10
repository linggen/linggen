// FoxBody — Yinyue's fox form for the web stage (PetStage owns the renderer,
// the scene and which form shows; this only loads and moves the fox).
//
// The model is a glTF with its own clips (no VRM humanoid): she stands and
// looks about, and now and then lies down for a while and gets up again. Only
// the in-place clips are used — the others carry root motion and would walk
// her out of frame. In this model "Sit" means lying down.

import * as THREE from 'three';
import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js';

const STAND = 'Fox_Idle';
const LIE_DOWN = 'Fox_Sit1';
const LYING = 'Fox_Sit2_Idle';
const STAND_UP = 'Fox_Sit3_StandUp';

/** The stage's lights are set for the girl's toon shading; a lit (PBR) coat
 *  takes about half of them, so her fur is lifted to read white as in her art. */
const FUR_LIFT = 1.55;

type Phase = 'standing' | 'lying_down' | 'lying' | 'standing_up';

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

  private constructor(private model: THREE.Object3D, clips: THREE.AnimationClip[]) {
    for (const c of clips) this.clips.set(c.name, c);
    this.mixer = new THREE.AnimationMixer(model);
    this.mixer.addEventListener('finished', () => this.onOneShotEnd());
    model.traverse((o) => {
      o.frustumCulled = false; // skinned bounds are the bind pose, not hers
      const mats = (o as THREE.Mesh).material;
      for (const m of Array.isArray(mats) ? mats : mats ? [mats] : []) {
        if (m instanceof THREE.MeshStandardMaterial) m.color.multiplyScalar(FUR_LIFT);
      }
    });
  }

  /** Load the model and stand it `height` tall on the origin, facing the camera. */
  static async load(url: string, height: number): Promise<FoxBody> {
    const gltf = await new GLTFLoader().loadAsync(url);
    const fox = new FoxBody(gltf.scene, gltf.animations);
    fox.fit(height);
    return fox;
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
    this.phase = 'standing';
    this.phaseUntil = this.time + rand(14, 24);
    this.play(STAND, true, 0);
  }

  update(dt: number) {
    this.time += dt;
    this.mixer.update(dt);
    if (this.time < this.phaseUntil) return;
    if (this.phase === 'standing') this.toPhase('lying_down');
    else if (this.phase === 'lying') this.toPhase('standing_up');
  }

  private toPhase(p: Phase) {
    this.phase = p;
    switch (p) {
      case 'standing':
        this.phaseUntil = this.time + rand(14, 24);
        this.play(STAND, true);
        break;
      case 'lying_down':
        this.phaseUntil = Infinity; // the clip's end moves her on
        this.play(LIE_DOWN, false);
        break;
      case 'lying':
        this.phaseUntil = this.time + rand(10, 18);
        this.play(LYING, true);
        break;
      case 'standing_up':
        this.phaseUntil = Infinity;
        this.play(STAND_UP, false);
        break;
    }
  }

  private onOneShotEnd() {
    if (this.phase === 'lying_down') this.toPhase('lying');
    else if (this.phase === 'standing_up') this.toPhase('standing');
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
