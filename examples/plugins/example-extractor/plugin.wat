;; example-extractor: `extract` hook (Plugin ABI v1, zero WASI).
;;
;; Fetches https://cdn.example.test/index.html through the daemon-mediated `env::host_http_get`
;; (the manifest allow-lists exactly `cdn.example.test`), scans the body for `https://` URLs and
;; returns {"candidates":["https://...", ...]} (<= 16 candidates).
;;
;; Memory map (4 pages): 0x0010 URL const | 0x0040 JSON prefix | 0x0400.. input (bump alloc)
;;                       0x10000 HTTP body (<= 128 KiB) | 0x30000 output (< 60 KiB)
(module
  (import "env" "host_http_get" (func $http (param i32 i32 i32 i32) (result i32)))
  (import "env" "host_log" (func $log (param i32 i32 i32)))
  (memory (export "memory") 4)
  (data (i32.const 16) "https://cdn.example.test/index.html")
  (data (i32.const 64) "{\"candidates\":[")
  (data (i32.const 96) "extract: scanning index")
  (global $bump (mut i32) (i32.const 1024))

  (func (export "downdeck_alloc") (param $n i32) (result i32)
    (local $p i32)
    (local.set $p (global.get $bump))
    (global.set $bump (i32.add (global.get $bump) (local.get $n)))
    (local.get $p))

  ;; 1 if `c` terminates a URL (whitespace, quote, backslash, angle brackets, DEL/non-ASCII).
  (func $is_stop (param $c i32) (result i32)
    (i32.or
      (i32.or (i32.le_u (local.get $c) (i32.const 32))
              (i32.ge_u (local.get $c) (i32.const 127)))
      (i32.or
        (i32.or (i32.eq (local.get $c) (i32.const 34)) (i32.eq (local.get $c) (i32.const 92)))
        (i32.or (i32.or (i32.eq (local.get $c) (i32.const 60)) (i32.eq (local.get $c) (i32.const 62)))
                (i32.eq (local.get $c) (i32.const 39))))))

  (func (export "downdeck_extract") (param $in_ptr i32) (param $in_len i32) (result i64)
    (local $n i32) (local $i i32) (local $j i32) (local $o i32) (local $len i32) (local $count i32)
    (call $log (i32.const 1) (i32.const 96) (i32.const 23))
    (local.set $n (call $http (i32.const 16) (i32.const 35) (i32.const 0x10000) (i32.const 0x20000)))
    (if (i32.lt_s (local.get $n) (i32.const 0)) (then (local.set $n (i32.const 0))))
    (memory.copy (i32.const 0x30000) (i32.const 64) (i32.const 15))
    (local.set $o (i32.const 0x3000F))
    (block $done
      (loop $scan
        (br_if $done (i32.gt_u (i32.add (local.get $i) (i32.const 8)) (local.get $n)))
        (if (i64.eq (i64.load (i32.add (i32.const 0x10000) (local.get $i)))
                    (i64.const 0x2f2f3a7370747468))   ;; "https://" little-endian
          (then
            (local.set $j (local.get $i))
            (block $end
              (loop $take
                (br_if $end (i32.ge_u (local.get $j) (local.get $n)))
                (br_if $end (call $is_stop (i32.load8_u (i32.add (i32.const 0x10000) (local.get $j)))))
                (local.set $j (i32.add (local.get $j) (i32.const 1)))
                (br $take)))
            (local.set $len (i32.sub (local.get $j) (local.get $i)))
            (if (i32.and
                  (i32.and (i32.lt_u (local.get $count) (i32.const 16))
                           (i32.le_u (local.get $len) (i32.const 2048)))
                  (i32.lt_u (i32.add (local.get $o) (i32.add (local.get $len) (i32.const 8)))
                            (i32.const 0x3F000)))
              (then
                (if (local.get $count)
                  (then (i32.store8 (local.get $o) (i32.const 44))
                        (local.set $o (i32.add (local.get $o) (i32.const 1)))))
                (i32.store8 (local.get $o) (i32.const 34))
                (memory.copy (i32.add (local.get $o) (i32.const 1))
                             (i32.add (i32.const 0x10000) (local.get $i))
                             (local.get $len))
                (local.set $o (i32.add (local.get $o) (i32.add (local.get $len) (i32.const 1))))
                (i32.store8 (local.get $o) (i32.const 34))
                (local.set $o (i32.add (local.get $o) (i32.const 1)))
                (local.set $count (i32.add (local.get $count) (i32.const 1)))))
            (local.set $i (local.get $j)))
          (else (local.set $i (i32.add (local.get $i) (i32.const 1)))))
        (br $scan)))
    (i32.store8 (local.get $o) (i32.const 93))                       ;; ]
    (i32.store8 (i32.add (local.get $o) (i32.const 1)) (i32.const 125)) ;; }
    (local.set $o (i32.add (local.get $o) (i32.const 2)))
    (i64.or
      (i64.shl (i64.const 0x30000) (i64.const 32))
      (i64.extend_i32_u (i32.sub (local.get $o) (i32.const 0x30000))))))
