// What a member's access looks like, for the settings page to show before it is
// saved. Display only: the host decides what anyone may do (design.md v3,
// delivery step 1). Every value here is handed in explicitly — role resources,
// device caps, session choices. Nothing is inferred from a role's name, its
// preset label, or an approval mode.

/** ask < auto < full: each admits everything the one before it does, and more. */
export type AccessMode = 'ask' | 'auto' | 'full';

export type AccessResources = {
  chat: boolean;
  /** Reading files on the host. */
  fileRead: boolean;
  /** Writing files on the host. */
  fileWrite: boolean;
  /** Allowed skill/app IDs. [] is no apps; only explicit IDs are allowed. */
  apps: string[];
};

/** A role: its grants, its starting mode and the highest mode it may ever reach. */
export type RoleAccess = {
  defaultMode: AccessMode;
  maximumMode: AccessMode;
  resources: AccessResources;
};

export type DeviceAccess = {
  /** Highest mode this device may use. */
  cap: AccessMode;
};

export type PreviewInput = {
  role: RoleAccess;
  device: DeviceAccess;
  /** The verified owner may reach Full Access; anyone else stops at Auto. */
  isOwner: boolean;
  /** The mode chosen for this session, or none to take the role default. */
  sessionMode?: AccessMode | null;
};

export type AccessPreview = {
  /** Highest mode this member may use on this device. */
  maximum: AccessMode;
  /** The mode a new turn would start at. */
  mode: AccessMode;
  resources: AccessResources;
};

const MODE_ORDER: readonly AccessMode[] = ['ask', 'auto', 'full'];

/** The lower of two modes. */
export function lowerMode(a: AccessMode, b: AccessMode): AccessMode {
  return MODE_ORDER.indexOf(a) <= MODE_ORDER.indexOf(b) ? a : b;
}

/**
 * The role's ceiling as this member and device may reach it: no higher than the
 * role maximum, no higher than the device cap, and Full Access only for the owner.
 */
export function effectiveMaximum(input: PreviewInput): AccessMode {
  const ownerCap: AccessMode = input.isOwner ? 'full' : 'auto';
  return lowerMode(lowerMode(input.role.maximumMode, input.device.cap), ownerCap);
}

/**
 * Preview a member's effective access. Returns fresh copies, so a caller that
 * edits the result never touches the input.
 */
export function previewAccess(input: PreviewInput): AccessPreview {
  const maximum = effectiveMaximum(input);
  const wanted = input.sessionMode ?? input.role.defaultMode;
  return {
    maximum,
    mode: lowerMode(wanted, maximum),
    resources: {
      chat: input.role.resources.chat,
      fileRead: input.role.resources.fileRead,
      fileWrite: input.role.resources.fileWrite,
      apps: [...input.role.resources.apps],
    },
  };
}