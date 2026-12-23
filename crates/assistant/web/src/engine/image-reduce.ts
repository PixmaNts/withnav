import { isRasterImage } from "@withnav/chat"

// Phone photos exceed what the host stores for one image: they are redrawn smaller here, before anything is sent. The
// drawing carries pixels only, so the place, the date and the device a photo was taken with are not in the new file.

/** Longest side of a redrawn image, in pixels. */
export const LONGEST_SIDE = 2048
const QUALITIES = [0.9, 0.82, 0.74, 0.66, 0.58, 0.5]
/** How much smaller each new attempt is once no quality fits. */
const STEP = 0.75
const SMALLEST_SIDE = 256

/** What was done to an image: `from`, its size before, and what the redrawing lost. */
export type Redrawn = { from: number; lostTransparency: boolean; mayLoseMotion: boolean }

/** An image by its type or name, whether or not a model or this browser reads it. A drawing (SVG) is a document. */
export const looksLikeImage = (f: File) =>
  isRasterImage(f) || (/^image\//.test(f.type) && !/svg/.test(f.type)) || /\.(hei[cf]|avif|bmp|tiff?|jxl)$/i.test(f.name)

type Picture = { source: CanvasImageSource; width: number; height: number; close: () => void }

/** The picture the right way up, or null when this browser cannot read it. */
async function decode(file: File): Promise<Picture | null> {
  try {
    const bitmap = await createImageBitmap(file, { imageOrientation: "from-image" })
    return { source: bitmap, width: bitmap.width, height: bitmap.height, close: () => bitmap.close() }
  } catch { /* some browsers read more formats in an <img>, HEIC on Safari for one */ }
  const url = URL.createObjectURL(file)
  try {
    const image = new Image()
    image.src = url
    await image.decode()
    return { source: image, width: image.naturalWidth, height: image.naturalHeight, close: () => URL.revokeObjectURL(url) }
  } catch {
    URL.revokeObjectURL(url)
    return null
  }
}

/** `picture` with its longest side at most `side`, on white when `opaque`. */
function draw(picture: Picture, side: number, opaque: boolean): { canvas: HTMLCanvasElement; pixels: CanvasRenderingContext2D } {
  const scale = Math.min(1, side / Math.max(picture.width, picture.height))
  const canvas = document.createElement("canvas")
  canvas.width = Math.max(1, Math.round(picture.width * scale))
  canvas.height = Math.max(1, Math.round(picture.height * scale))
  const pixels = canvas.getContext("2d")
  if (!pixels) throw new Error("no canvas")
  if (opaque) { pixels.fillStyle = "#fff"; pixels.fillRect(0, 0, canvas.width, canvas.height) }
  pixels.imageSmoothingQuality = "high"
  pixels.drawImage(picture.source, 0, 0, canvas.width, canvas.height)
  return { canvas, pixels }
}

const encode = (canvas: HTMLCanvasElement, type: string, quality?: number) =>
  new Promise<Blob | null>((done) => canvas.toBlob(done, type, quality))

function transparent({ canvas, pixels }: ReturnType<typeof draw>): boolean {
  const { data } = pixels.getImageData(0, 0, canvas.width, canvas.height)
  for (let at = 3; at < data.length; at += 4) if (data[at] < 255) return true
  return false
}

const EXTENSION: Record<string, string> = { "image/jpeg": "jpg", "image/webp": "webp", "image/png": "png" }

/**
 * `file` redrawn to weigh at most `limit` bytes, or null when this browser cannot read it. An opaque picture becomes a
 * JPEG; one with transparency a WebP, or a PNG where the browser writes no WebP, and a JPEG on white only when neither
 * fits at any size worth sending.
 */
export async function redraw(file: File, limit: number): Promise<{ file: File; how: Redrawn } | null> {
  const picture = await decode(file)
  if (!picture) return null
  try {
    const clear = transparent(draw(picture, LONGEST_SIDE, false))
    const longest = Math.min(LONGEST_SIDE, Math.max(picture.width, picture.height))
    for (const keep of clear ? [true, false] : [false]) {
      for (let side = longest; side === longest || side >= SMALLEST_SIDE; side = Math.floor(side * STEP)) {
        const { canvas } = draw(picture, side, !keep)
        for (const quality of QUALITIES) {
          const blob = await encode(canvas, keep ? "image/webp" : "image/jpeg", quality)
          if (blob && EXTENSION[blob.type] && blob.size <= limit) {
            const name = `${file.name.replace(/\.[^.]*$/, "") || "image"}.${EXTENSION[blob.type]}`
            const how = { from: file.size, lostTransparency: clear && !keep, mayLoseMotion: /^image\/(gif|webp)$/.test(file.type) }
            return { file: new File([blob], name, { type: blob.type, lastModified: file.lastModified }), how }
          }
          // A PNG in answer to a WebP: the browser writes none, and a quality changes nothing to a PNG.
          if (blob?.type === "image/png") break
        }
      }
    }
    return null
  } catch {
    return null
  } finally {
    picture.close()
  }
}
