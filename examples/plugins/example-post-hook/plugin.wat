;; example-post-hook: `post_hook` hook (Plugin ABI v1, zero WASI, zero host imports).
;;
;; Input: non-secret completed-download metadata
;;   {"filename":"..","total_bytes":N,"blake3":"..","sha256":"..","category":"archive"}
;; Output: {"tags":["<category>"],"note":"annotated by example-post-hook"}
;; The category is copied only if it is 1..32 chars of [a-z0-9_-]; otherwise "uncategorized".
;;
;; Memory map (2 pages): 0x0010 `"category":"` | 0x0040 prefix | 0x0080 suffix | 0x0100 "uncategorized"
;;                       0x0400.. input (bump alloc) | 0x10000 output
(module
  (memory (export "memory") 2)
  (data (i32.const 16) "\"category\":\"")
  (data (i32.const 64) "{\"tags\":[\"")
  (data (i32.const 128) "\"],\"note\":\"annotated by example-post-hook\"}")
  (data (i32.const 256) "uncategorized")
  (global $bump (mut i32) (i32.const 1024))

  (func (export "downdeck_alloc") (param $n i32) (result i32)
    (local $p i32)
    (local.set $p (global.get $bump))
    (global.set $bump (i32.add (global.get $bump) (local.get $n)))
    (local.get $p))

  (func $tag_char (param $c i32) (result i32)
    (i32.or
      (i32.or (i32.and (i32.ge_u (local.get $c) (i32.const 97)) (i32.le_u (local.get $c) (i32.const 122)))
              (i32.and (i32.ge_u (local.get $c) (i32.const 48)) (i32.le_u (local.get $c) (i32.const 57))))
      (i32.or (i32.eq (local.get $c) (i32.const 95)) (i32.eq (local.get $c) (i32.const 45)))))

  (func (export "downdeck_post_hook") (param $in_ptr i32) (param $in_len i32) (result i64)
    (local $i i32) (local $v i32) (local $k i32) (local $len i32) (local $o i32) (local $ok i32)
    (local.set $v (i32.const -1))
    ;; find `"category":"` (12 bytes) in the input
    (block $found
      (loop $find
        (br_if $found (i32.gt_s (i32.add (local.get $i) (i32.const 12)) (local.get $in_len)))
        (local.set $ok (i32.const 1))
        (local.set $k (i32.const 0))
        (block $mismatch
          (loop $cmp
            (br_if $mismatch (i32.ge_u (local.get $k) (i32.const 12)))
            (if (i32.ne (i32.load8_u (i32.add (local.get $in_ptr) (i32.add (local.get $i) (local.get $k))))
                        (i32.load8_u (i32.add (i32.const 16) (local.get $k))))
              (then (local.set $ok (i32.const 0)) (br $mismatch)))
            (local.set $k (i32.add (local.get $k) (i32.const 1)))
            (br $cmp)))
        (if (local.get $ok)
          (then (local.set $v (i32.add (local.get $i) (i32.const 12))) (br $found)))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $find)))
    ;; measure the value (until `"`), validating the tag alphabet
    (local.set $len (i32.const 0))
    (local.set $ok (i32.ne (local.get $v) (i32.const -1)))
    (if (local.get $ok)
      (then
        (block $stop
          (loop $m
            (br_if $stop (i32.ge_s (i32.add (local.get $v) (local.get $len)) (local.get $in_len)))
            (local.set $k (i32.load8_u (i32.add (local.get $in_ptr) (i32.add (local.get $v) (local.get $len)))))
            (br_if $stop (i32.eq (local.get $k) (i32.const 34)))
            (if (i32.eqz (call $tag_char (local.get $k)))
              (then (local.set $ok (i32.const 0)) (br $stop)))
            (local.set $len (i32.add (local.get $len) (i32.const 1)))
            (br_if $stop (i32.gt_u (local.get $len) (i32.const 32)))
            (br $m)))
        (if (i32.or (i32.eqz (local.get $len)) (i32.gt_u (local.get $len) (i32.const 32)))
          (then (local.set $ok (i32.const 0))))))
    (memory.copy (i32.const 0x10000) (i32.const 64) (i32.const 10))
    (local.set $o (i32.const 0x1000A))
    (if (local.get $ok)
      (then
        (memory.copy (local.get $o) (i32.add (local.get $in_ptr) (local.get $v)) (local.get $len))
        (local.set $o (i32.add (local.get $o) (local.get $len))))
      (else
        (memory.copy (local.get $o) (i32.const 256) (i32.const 13))
        (local.set $o (i32.add (local.get $o) (i32.const 13)))))
    (memory.copy (local.get $o) (i32.const 128) (i32.const 43))
    (local.set $o (i32.add (local.get $o) (i32.const 43)))
    (i64.or
      (i64.shl (i64.const 0x10000) (i64.const 32))
      (i64.extend_i32_u (i32.sub (local.get $o) (i32.const 0x10000))))))
