// candle-web: audio_
function(Module) {
    "use strict";
    // candle-web-part: codec.js audio_probe_json audio_convert_json audio_trim_json audio_merge_json audio_normalize_json audio_waveform_json audio_extract_pcm_json audio_encode_pcm_json
    // Shared by reachable operations. Applications that only inspect metadata
    // need no codec until they actually transfer bytes.
    // candle-web-part: encoders.js audio_convert_json audio_trim_json audio_merge_json audio_normalize_json audio_encode_pcm_json
    let compiled, session, compressor, pending;
    // MP3 and Ogg use a separate module. Only conversion and editing programs
    // carry its bytes. No application memory or file handles are exported to it.
    function compress(mode, source, len, rate, channels, kbps) {
        const bytes = len * 4;
        if (bytes <= 0 || bytes > 268435456) return -1;
        const data = new Uint8Array(session.memory.buffer, source, bytes);
        if (!compressor) {
            const module = Uint8Array.fromBase64 ? Uint8Array.fromBase64(embeddedEncoders) :
                Uint8Array.from(atob(embeddedEncoders), ch => ch.charCodeAt(0));
            compressor = new WebAssembly.Module(module);
        }
        const encoder = new WebAssembly.Instance(compressor, {
            env: { emscripten_notify_memory_growth() {} },
            wasi_snapshot_preview1: {
                fd_write: () => 8, fd_seek: () => 8, fd_close: () => 8,
                proc_exit(code) { throw Error("Encoder stopped (" + code + ")"); }
            }
        }).exports;
        encoder._initialize?.();
        const input = encoder.reserve(bytes);
        if (!input) return -1;
        new Uint8Array(encoder.memory.buffer, input, bytes).set(data);
        const n = encoder.encode(mode, rate, channels, kbps);
        if (n > 0) pending = new Uint8Array(encoder.memory.buffer, encoder.output(), n);
        return n;
    }
    function transfer(address, bytes) {
        if (pending?.length !== bytes) return -1;
        new Uint8Array(session.memory.buffer, address, bytes).set(pending);
        pending = null;
        return bytes;
    }
    function loadCodec() {
        if (!compiled) {
            const bytes = Uint8Array.fromBase64 ? Uint8Array.fromBase64(embeddedCodec) :
                Uint8Array.from(atob(embeddedCodec), ch => ch.charCodeAt(0));
            compiled = new WebAssembly.Module(bytes);
        }
        session ??= new WebAssembly.Instance(compiled, {cmedia:{compress,transfer}}).exports;
        return session;
    }
    const files = Module.candleFiles ??= new Map();
    const encode = new TextEncoder(), decode = new TextDecoder();
    function manifest() {
        const formats = [
            {name:"wav",codec:"pcm_s16le",lossless:true,extensions:["wav","wave"]},
            {name:"ogg",codec:"vorbis",lossless:false,extensions:["ogg","oga"]},
            {name:"mp3",codec:"mp3",lossless:false,extensions:["mp3"]},
            {name:"flac",codec:"flac",lossless:true,extensions:["flac"]},
            {name:"aac",codec:"aac",lossless:false,extensions:["aac","adts"]},
            {name:"m4a",codec:"aac",lossless:false,extensions:["m4a"]},
            {name:"mp4",codec:"aac",lossless:false,extensions:["mp4"]},
            {name:"mkv",codec:"aac",lossless:false,extensions:["mkv","matroska"]}
        ];
        return JSON.stringify({ok:true,backend:"web",formats});
    }
    function key(path) {
        const name = Module.candleFileOps?.key(path) ?? path;
        if (!name || name.includes("\0") || /^[a-z][a-z0-9+.-]*:/i.test(name))
            throw Error("Invalid browser path");
        return name;
    }
    function destination(path, overwrite) {
        const name=key(path);
        if (!overwrite && files.has(name)) throw Error("Output already exists: "+path);
        if (Module.candleFileOps && !Module.candleFileOps.valid(name))
            throw Error("Invalid output path: "+path);
        return name;
    }
    // Keep both the old file and the external filesystem untouched on any failure.
    function run(op, argv) {
        try {
            const writes = op!==1 && op!==6;
            const out = writes ? destination(argv[1],argv[argv.length-1]) : "";
            const sources = op===4 ? JSON.parse(argv[0]) : [argv[0]];
            if (!Array.isArray(sources) || !sources.length) throw Error("Missing audio input");
            const args = encode.encode(JSON.stringify(argv,(_,x)=>typeof x==="bigint"?Number(x):x));
            if (args.length>1048576) throw Error("Audio request too large");
            let total=0;
            const engine=loadCodec();
            for (const path of new Set(sources)) {
                const bytes = files.get(key(path));
                if (!bytes) throw Error("Missing browser file: "+path);
                const name = encode.encode(path);
                const size = name.length+bytes.length;
                total += size;
                if (total>268435456) throw Error("Audio input exceeds 256 MiB");
                const addr=engine.reserve(size);
                if (!addr) throw Error("Cannot stage audio input");
                const view=new Uint8Array(engine.memory.buffer,addr,size);
                view.set(name);
                view.set(bytes,name.length);
                if (!engine.input(name.length)) throw Error("Invalid audio path");
            }
            const request=engine.reserve(args.length);
            if (!request) throw Error("Cannot allocate audio request");
            new Uint8Array(engine.memory.buffer,request,args.length).set(args);
            const length=engine.perform(op);
            const reply=decode.decode(new Uint8Array(engine.memory.buffer,engine.response(),length));
            if (writes) {
                const status=JSON.parse(reply);
                if (status.ok) {
                    const size=engine.size();
                    if (!size || size!==status.sizeBytes) throw Error("Incomplete audio output");
                    const data=new Uint8Array(engine.memory.buffer,engine.output(),size).slice();
                    if (Module.candleFileOps) Module.candleFileOps.put(out,data);
                    else files.set(out,data);
                }
            }
            return reply;
        } catch (error) {
            session=null;
            return JSON.stringify({ok:false,error:"Audio: "+error.message});
        } finally {
            pending=null;
            if (session?.memory.buffer.byteLength > 64 * 1024 * 1024) session=null;
            else session?.clear();
        }
    }
    return {
        formats_json: manifest,
        probe_json: (...a)=>run(1,a),
        convert_json: (...a)=>run(2,a),
        trim_json: (...a)=>run(3,a),
        merge_json: (...a)=>run(4,a),
        normalize_json: (...a)=>run(5,a),
        waveform_json: (...a)=>run(6,a),
        extract_pcm_json: (...a)=>run(7,a),
        encode_pcm_json: (...a)=>run(8,a)
    };
}
