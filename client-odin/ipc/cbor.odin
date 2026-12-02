// SPDX-License-Identifier: GPL-3.0-or-later
package ipc

import "core:unicode/utf8"

MAX_FRAME_LEN :: 1 << 20
MAX_NESTING_DEPTH :: 32

Cbor_Writer :: struct {
	buf: [dynamic]u8,
}

cbor_writer_init :: proc(allocator := context.allocator) -> Cbor_Writer {
	return Cbor_Writer{buf = make([dynamic]u8, 0, 256, allocator)}
}

cbor_writer_destroy :: proc(w: ^Cbor_Writer) {
	delete(w.buf)
	w.buf = nil
}

cbor_write_head :: proc(w: ^Cbor_Writer, major: u8, val: u64) {
	m := major << 5
	if val < 24 {
		append(&w.buf, m | u8(val))
	} else if val <= 0xff {
		append(&w.buf, m | 24, u8(val))
	} else if val <= 0xffff {
		append(&w.buf, m | 25, u8(val >> 8), u8(val))
	} else if val <= 0xffff_ffff {
		append(&w.buf, m | 26, u8(val >> 24), u8(val >> 16), u8(val >> 8), u8(val))
	} else {
		append(
			&w.buf,
			m | 27,
			u8(val >> 56),
			u8(val >> 48),
			u8(val >> 40),
			u8(val >> 32),
			u8(val >> 24),
			u8(val >> 16),
			u8(val >> 8),
			u8(val),
		)
	}
}

cbor_write_uint :: proc(w: ^Cbor_Writer, val: u64) {
	cbor_write_head(w, 0, val)
}

cbor_write_bool :: proc(w: ^Cbor_Writer, val: bool) {
	append(&w.buf, 0xf5 if val else 0xf4)
}

cbor_write_bytes :: proc(w: ^Cbor_Writer, data: []u8) {
	cbor_write_head(w, 2, u64(len(data)))
	append(&w.buf, ..data)
}

cbor_write_text :: proc(w: ^Cbor_Writer, text: string) {
	cbor_write_head(w, 3, u64(len(text)))
	append(&w.buf, ..transmute([]u8)text)
}

cbor_write_array :: proc(w: ^Cbor_Writer, count: int) {
	cbor_write_head(w, 4, u64(count))
}

cbor_write_map :: proc(w: ^Cbor_Writer, count: int) {
	cbor_write_head(w, 5, u64(count))
}

cbor_write_raw :: proc(w: ^Cbor_Writer, raw: []u8) {
	append(&w.buf, ..raw)
}

// Wrap a validated CBOR map payload with a 4-byte big-endian length header.
frame_encode :: proc(payload: []u8, allocator := context.allocator) -> ([]u8, bool) {
	if !validate_cbor_frame_payload(payload) {
		return nil, false
	}
	n := u32(len(payload))
	out := make([]u8, 4 + len(payload), allocator)
	out[0] = u8(n >> 24)
	out[1] = u8(n >> 16)
	out[2] = u8(n >> 8)
	out[3] = u8(n)
	copy(out[4:], payload)
	return out, true
}

frame_parse_header :: proc(hdr: [4]u8) -> (int, bool) {
	n := (u32(hdr[0]) << 24) | (u32(hdr[1]) << 16) | (u32(hdr[2]) << 8) | u32(hdr[3])
	if n == 0 || int(n) > MAX_FRAME_LEN {
		return 0, false
	}
	return int(n), true
}

@(private)
read_cbor_arg :: proc(data: []u8, pos: ^int, additional: u8) -> (u64, bool) {
	if additional < 24 {
		return u64(additional), true
	}
	if additional <= 27 {
		width := 1 << (additional - 24)
		if len(data) - pos^ < width {
			return 0, false
		}
		val: u64
		for i in 0 ..< width {
			val = (val << 8) | u64(data[pos^ + i])
		}
		pos^ += width
		return val, true
	}
	// Reject indefinite-length (31) and reserved (28..=30).
	return 0, false
}

// Iterative validator matching crates/ws-proto/src/frame.rs:
// requires non-empty <= 1 MiB, top-level definite CBOR map, definite-length only,
// nesting depth <= 32, valid UTF-8 text strings, and zero trailing bytes.
validate_cbor_frame_payload :: proc(data: []u8) -> bool {
	if len(data) == 0 || len(data) > MAX_FRAME_LEN {
		return false
	}
	if (data[0] & 0xe0) != 0xa0 {
		return false
	}
	pos := 0
	open_items: [MAX_NESTING_DEPTH]u64
	depth := 0
	root_complete := false

	for !root_complete {
		if pos >= len(data) {
			return false
		}
		initial := data[pos]
		pos += 1
		major := initial >> 5
		additional := initial & 0x1f
		arg, ok := read_cbor_arg(data, &pos, additional)
		if !ok {
			return false
		}

		completed := false
		switch major {
		case 0, 1, 7:
			completed = true
		case 2, 3:
			if arg > u64(len(data) - pos) {
				return false
			}
			slen := int(arg)
			if major == 3 && !utf8.valid_string(string(data[pos:pos + slen])) {
				return false
			}
			pos += slen
			completed = true
		case 4, 5, 6:
			if depth >= MAX_NESTING_DEPTH {
				return false
			}
			children: u64
			switch major {
			case 4:
				children = arg
			case 5:
				if arg > (max(u64) / 2) {
					return false
				}
				children = arg * 2
			case 6:
				children = 1
			}
			if children == 0 {
				completed = true
			} else {
				open_items[depth] = children
				depth += 1
			}
		case:
			return false
		}

		if completed {
			if depth == 0 {
				root_complete = true
			} else {
				for {
					open_items[depth - 1] -= 1
					if open_items[depth - 1] != 0 {
						break
					}
					depth -= 1
					if depth == 0 {
						root_complete = true
						break
					}
				}
			}
		}
	}

	return pos == len(data)
}

Cbor_Reader :: struct {
	data: []u8,
	pos:  int,
}

cbor_reader_init :: proc(data: []u8) -> Cbor_Reader {
	return Cbor_Reader{data = data, pos = 0}
}

cbor_read_head :: proc(r: ^Cbor_Reader) -> (major: u8, arg: u64, ok: bool) {
	if r.pos >= len(r.data) {
		return 0, 0, false
	}
	initial := r.data[r.pos]
	r.pos += 1
	major = initial >> 5
	additional := initial & 0x1f
	arg, ok = read_cbor_arg(r.data, &r.pos, additional)
	return
}

cbor_read_uint :: proc(r: ^Cbor_Reader) -> (u64, bool) {
	major, arg, ok := cbor_read_head(r)
	if !ok || major != 0 {
		return 0, false
	}
	return arg, true
}

cbor_read_bool :: proc(r: ^Cbor_Reader) -> (bool, bool) {
	if r.pos >= len(r.data) {
		return false, false
	}
	b := r.data[r.pos]
	if b == 0xf4 {
		r.pos += 1
		return false, true
	}
	if b == 0xf5 {
		r.pos += 1
		return true, true
	}
	return false, false
}

cbor_read_bytes :: proc(r: ^Cbor_Reader) -> ([]u8, bool) {
	major, arg, ok := cbor_read_head(r)
	if !ok || major != 2 || arg > u64(len(r.data) - r.pos) {
		return nil, false
	}
	n := int(arg)
	s := r.data[r.pos:r.pos + n]
	r.pos += n
	return s, true
}

cbor_read_text :: proc(r: ^Cbor_Reader) -> (string, bool) {
	major, arg, ok := cbor_read_head(r)
	if !ok || major != 3 || arg > u64(len(r.data) - r.pos) {
		return "", false
	}
	n := int(arg)
	s := string(r.data[r.pos:r.pos + n])
	if !utf8.valid_string(s) {
		return "", false
	}
	r.pos += n
	return s, true
}

cbor_read_array_len :: proc(r: ^Cbor_Reader) -> (int, bool) {
	major, arg, ok := cbor_read_head(r)
	if !ok || major != 4 || arg > u64(len(r.data) - r.pos) {
		return 0, false
	}
	return int(arg), true
}

cbor_read_map_len :: proc(r: ^Cbor_Reader) -> (int, bool) {
	major, arg, ok := cbor_read_head(r)
	if !ok || major != 5 || arg > u64(len(r.data) - r.pos) {
		return 0, false
	}
	return int(arg), true
}

cbor_skip_item :: proc(r: ^Cbor_Reader) -> bool {
	open_items: [MAX_NESTING_DEPTH]u64
	depth := 0
	done := false

	for !done {
		major, arg, ok := cbor_read_head(r)
		if !ok {
			return false
		}
		completed := false
		switch major {
		case 0, 1, 7:
			completed = true
		case 2, 3:
			if arg > u64(len(r.data) - r.pos) {
				return false
			}
			r.pos += int(arg)
			completed = true
		case 4, 5, 6:
			if depth >= MAX_NESTING_DEPTH {
				return false
			}
			children: u64
			switch major {
			case 4:
				children = arg
			case 5:
				if arg > (max(u64) / 2) {
					return false
				}
				children = arg * 2
			case 6:
				children = 1
			}
			if children == 0 {
				completed = true
			} else {
				open_items[depth] = children
				depth += 1
			}
		case:
			return false
		}
		if completed {
			if depth == 0 {
				done = true
			} else {
				for {
					open_items[depth - 1] -= 1
					if open_items[depth - 1] != 0 {
						break
					}
					depth -= 1
					if depth == 0 {
						done = true
						break
					}
				}
			}
		}
	}
	return true
}

cbor_read_raw_slice :: proc(r: ^Cbor_Reader) -> ([]u8, bool) {
	start := r.pos
	if !cbor_skip_item(r) {
		return nil, false
	}
	return r.data[start:r.pos], true
}
