// The network's part of the web APIs, first (work package W2; script-api.md
// section 9.1; TODO-7704 step 2): the Streams standard's classes from the
// bundled ponyfill (WebStreams, written in front of this by the host) and
// the Encoding standard's TextDecoderStream and TextEncoderStream over
// them. Only the prelude of a context with `network: true` holds it, with
// fetch.js and sockets.js after it; it uses the names of encoding_url.js,
// which comes before it.

// Streams (Streams standard) --------------------------------------------------

const {
  ReadableStream, ReadableStreamDefaultReader, ReadableStreamBYOBReader, ReadableStreamBYOBRequest, ReadableByteStreamController,
  ReadableStreamDefaultController, WritableStream, WritableStreamDefaultWriter, WritableStreamDefaultController, TransformStream,
  TransformStreamDefaultController, ByteLengthQueuingStrategy, CountQueuingStrategy,
} = WebStreams;

// Whether a stream has been read from or cancelled (Streams standard
// section 4.9.6, "disturbed"), which the ponyfill keeps under this name
// and the Fetch standard's body needs. The ponyfill is pinned to one
// version, and the crate's tests hold this to it.
function isDisturbed(stream) {
  return stream._disturbed === true;
}

// Encoding standard section 7.4 and 7.5: the two as transform streams.
class TextDecoderStream {
  #decoder;
  #transform;
  constructor(label = "utf-8", options = undefined) {
    const decoder = new TextDecoder(label, options);
    this.#decoder = decoder;
    this.#transform = new TransformStream(bare({
      transform(chunk, controller) {
        const text = decoder.decode(viewOf(chunk, "a TextDecoderStream"), { stream: true });
        if (text !== "") controller.enqueue(text);
      },
      flush(controller) {
        const text = decoder.decode();
        if (text !== "") controller.enqueue(text);
      },
    }));
  }
  get encoding() { return this.#decoder.encoding; }
  get fatal() { return this.#decoder.fatal; }
  get ignoreBOM() { return this.#decoder.ignoreBOM; }
  get readable() { return this.#transform.readable; }
  get writable() { return this.#transform.writable; }
}

class TextEncoderStream {
  #transform;
  constructor() {
    // A high surrogate at a chunk's end waits for its low half (section 7.5).
    let pending = "";
    this.#transform = new TransformStream(bare({
      transform(chunk, controller) {
        let text = pending + String(chunk);
        pending = "";
        const last = text.charCodeAt(text.length - 1);
        if (last >= 0xd800 && last <= 0xdbff) {
          pending = text.slice(-1);
          text = text.slice(0, -1);
        }
        if (text !== "") controller.enqueue(utf8Encode(usv(text)));
      },
      flush(controller) {
        if (pending !== "") controller.enqueue(utf8Encode(usv(pending)));
      },
    }));
  }
  get encoding() { return "utf-8"; }
  get readable() { return this.#transform.readable; }
  get writable() { return this.#transform.writable; }
}

for (const [name, value] of Object.entries({
  ReadableStream, ReadableStreamDefaultReader, ReadableStreamBYOBReader, ReadableStreamBYOBRequest, ReadableByteStreamController,
  ReadableStreamDefaultController, WritableStream, WritableStreamDefaultWriter, WritableStreamDefaultController, TransformStream,
  TransformStreamDefaultController, ByteLengthQueuingStrategy, CountQueuingStrategy, TextEncoderStream, TextDecoderStream,
})) {
  define(name, value);
}
