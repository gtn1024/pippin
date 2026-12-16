export const connect: (
  host: string,
  user: string,
  password: string,
  port: number,
  sessionMode: string,
  renderScale: number,
  autoResize: boolean,
  swapCtrlCmd: boolean,
  density: number
) => boolean;

export const disconnect: () => void;
export const restart: () => boolean;
export const setRenderScale: (scale: number) => void;
export const setDensity: (density: number) => void;
export const onPointer: (action: number, button: number, nx: number, ny: number) => void;
export const onScroll: (deltaY: number, nx: number, ny: number) => void;
export const onKey: (
  pressed: boolean,
  keyCode: number,
  shift: boolean,
  ctrl: boolean,
  alt: boolean,
  meta: boolean,
  unicode: number
) => void;
export const onBlur: () => void;
export const getStatus: () => string;
export const selfTestDecoder: () => string;
export const startHevcDemo: (data: ArrayBuffer) => boolean;
export const stopHevcDemo: () => void;
export const getDemoResult: () => string;
