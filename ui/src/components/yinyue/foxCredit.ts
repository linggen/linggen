// Yinyue's fox form is a third-party model under CC BY 4.0: "Fox" by pxltiger
// (Sketchfab), recoloured white. The file is not in this public repo
// (ui/public/.gitignore); a build that has it serves it, one that lacks it
// keeps her the girl. Its credit shows wherever the fox is shown and only
// then: YinyueAvatar renders it once `PetStage.loadFox(FOX_URL)` succeeds.
// Kept apart from petFox.ts so the page's main bundle does not pull three.js.

/** Where the page loads the fox model from (ui/public, embedded in the build). */
export const FOX_URL = '/yinyue-fox.glb';

/** The CC BY attribution: title, author, source, licence, and the change made. */
export const FOX_CREDIT = {
  title: 'Fox',
  author: 'pxltiger',
  source: 'https://sketchfab.com/3d-models/fox-39f97fe58f0b47ce80b6e02814001dd7',
  licence: 'CC BY 4.0',
  licenceUrl: 'https://creativecommons.org/licenses/by/4.0/',
  change: 'recoloured',
} as const;
