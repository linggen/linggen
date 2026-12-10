// MorphEffect — the spell drawn when Yinyue changes between girl and fox:
// blue foxfire spiralling up around her, a flash at the moment of change, and
// a gold ring spreading on the ground. PetStage starts it and swaps the bodies
// at its peak (`PEAK`), under the flash.

import * as THREE from 'three';

/** Seconds, start to end. */
export const MORPH_DURATION = 1.3;
/** Fraction of the duration at which the bodies swap (the flash is brightest). */
export const PEAK = 0.5;

const COUNT = 240;
// Deep enough to read over a white page as well as a dark desktop (her pet
// window is transparent), so drawn with normal blending, not additive.
const FOXFIRE = new THREE.Color('#2f8cff');
const MOONLIGHT = new THREE.Color('#9fd4ff');
const GOLD = new THREE.Color('#f0a92e');

/** A soft round dot, drawn once. */
function glowTexture(): THREE.Texture {
  const c = document.createElement('canvas');
  c.width = c.height = 64;
  const g = c.getContext('2d')!;
  const grad = g.createRadialGradient(32, 32, 0, 32, 32, 32);
  grad.addColorStop(0, 'rgba(255,255,255,1)');
  grad.addColorStop(0.35, 'rgba(255,255,255,0.55)');
  grad.addColorStop(1, 'rgba(255,255,255,0)');
  g.fillStyle = grad;
  g.fillRect(0, 0, 64, 64);
  const t = new THREE.CanvasTexture(c);
  t.colorSpace = THREE.SRGBColorSpace;
  return t;
}

const glow = (map: THREE.Texture) => ({ map, transparent: true, depthWrite: false });

export class MorphEffect {
  private group = new THREE.Group();
  private tex = glowTexture();
  private points: THREE.Points;
  private pointsMat: THREE.PointsMaterial;
  private flash: THREE.Sprite;
  private ring: THREE.Mesh;
  private seed = new Float32Array(COUNT * 4); // start angle, radius, rise, start height
  private t = -1;
  private height = 1;

  constructor(scene: THREE.Scene) {
    const geo = new THREE.BufferGeometry();
    geo.setAttribute('position', new THREE.BufferAttribute(new Float32Array(COUNT * 3), 3));
    const colors = new Float32Array(COUNT * 3);
    for (let i = 0; i < COUNT; i++) {
      const r = Math.random();
      const c = r < 0.18 ? GOLD : r < 0.55 ? MOONLIGHT : FOXFIRE;
      colors.set([c.r, c.g, c.b], i * 3);
    }
    geo.setAttribute('color', new THREE.BufferAttribute(colors, 3));
    this.pointsMat = new THREE.PointsMaterial({ ...glow(this.tex), vertexColors: true, size: 0.05, sizeAttenuation: true });
    this.points = new THREE.Points(geo, this.pointsMat);
    this.points.frustumCulled = false;

    this.flash = new THREE.Sprite(new THREE.SpriteMaterial({ ...glow(this.tex), color: '#6cbcff' }));
    this.ring = new THREE.Mesh(
      new THREE.RingGeometry(0.82, 1, 64),
      new THREE.MeshBasicMaterial({ color: GOLD, transparent: true, depthWrite: false, side: THREE.DoubleSide }),
    );
    this.ring.rotation.x = -Math.PI / 2;

    this.group.add(this.points, this.flash, this.ring);
    this.group.visible = false;
    scene.add(this.group);
  }

  get running(): boolean { return this.t >= 0; }

  /** Begin around a body `height` tall standing at `ground`. */
  start(ground: THREE.Vector3, height: number) {
    this.height = height;
    this.group.position.copy(ground);
    for (let i = 0; i < COUNT; i++) {
      this.seed[i * 4] = Math.random() * Math.PI * 2;
      this.seed[i * 4 + 1] = height * (0.12 + Math.random() * 0.22);
      this.seed[i * 4 + 2] = 0.5 + Math.random() * 0.9;
      this.seed[i * 4 + 3] = Math.random() * 0.7;
    }
    this.pointsMat.size = height * 0.06;
    this.t = 0;
    this.group.visible = true;
    this.update(0);
  }

  update(dt: number) {
    if (this.t < 0) return;
    this.t += dt;
    const p = this.t / MORPH_DURATION;
    if (p >= 1) {
      this.t = -1;
      this.group.visible = false;
      return;
    }
    const h = this.height;
    const pos = this.points.geometry.getAttribute('position') as THREE.BufferAttribute;
    for (let i = 0; i < COUNT; i++) {
      const a = this.seed[i * 4] + p * 5; // spiral upward
      const r = this.seed[i * 4 + 1] * (1.15 - 0.6 * p);
      const y = h * (this.seed[i * 4 + 3] + p * this.seed[i * 4 + 2]);
      pos.setXYZ(i, Math.cos(a) * r, y, Math.sin(a) * r);
    }
    pos.needsUpdate = true;
    this.pointsMat.opacity = Math.sin(Math.PI * p);

    const peak = Math.exp(-(((p - PEAK) / 0.13) ** 2));
    this.flash.position.set(0, h * 0.45, 0);
    this.flash.scale.setScalar(h * (0.35 + 0.75 * peak));
    this.flash.material.opacity = 0.9 * peak;

    const ring = h * (0.15 + 0.55 * p);
    this.ring.scale.set(ring, ring, 1);
    this.ring.position.y = 0.005;
    (this.ring.material as THREE.MeshBasicMaterial).opacity = 0.9 * (1 - p);
  }

  dispose() {
    this.group.removeFromParent();
    this.points.geometry.dispose();
    this.pointsMat.dispose();
    this.flash.material.dispose();
    this.ring.geometry.dispose();
    (this.ring.material as THREE.Material).dispose();
    this.tex.dispose();
  }
}
