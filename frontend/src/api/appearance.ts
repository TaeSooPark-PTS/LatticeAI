import { get, put } from "./base";

const path = "/api/appearance";

export const readAppearance = () => get(path, { chosen: false, bundle: null as unknown });
export const saveAppearance = (bundle: unknown) => put(path, { bundle }, {});
