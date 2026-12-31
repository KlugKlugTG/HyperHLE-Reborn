// For browsers that can't write WebP themselves, such as Safari.
import create from "../../node_modules/@jsquash/webp/codec/enc/webp_enc.js";
import { defaultOptions } from "@jsquash/webp/meta.js";

let module;
export async function encode(pixels, quality) {
    module ??= create({ noInitialRun: true, locateFile: () => "/vendor/webp.wasm" });
    const { data, width, height } = pixels;
    const result = (await module).encode(data, width, height, { ...defaultOptions, quality });
    if (!result) throw new Error("This picture can't be converted");
    return new Blob([result], { type: "image/webp" });
}
