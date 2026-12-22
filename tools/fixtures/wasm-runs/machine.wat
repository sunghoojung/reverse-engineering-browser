;; A small machine whose program is decrypted as it runs, so no captured bytes
;; show it: [0] is the program counter, [4] the running key, [8] the word that
;; was read last and [12] the result. The words begin at 64.
(module
  (memory (export "memory") 1)
  (table 3 funcref)
  (elem (i32.const 0) $halt $add $double)
  (type $handler (func (result i32)))
  (func $fetch
    (i32.store (i32.const 8)
      (i32.xor (i32.load offset=64 (i32.shl (i32.load (i32.const 0)) (i32.const 2)))
               (i32.load (i32.const 4))))
    (i32.store (i32.const 4) (i32.add (i32.load (i32.const 4)) (i32.load (i32.const 8))))
    (i32.store (i32.const 0) (i32.add (i32.load (i32.const 0)) (i32.const 1))))
  (func $halt (type $handler) (i32.const 0))
  (func $add (type $handler)
    (call $fetch)
    (i32.store (i32.const 12) (i32.add (i32.load (i32.const 12)) (i32.load (i32.const 8))))
    (i32.const 1))
  (func $double (type $handler)
    (i32.store (i32.const 12) (i32.shl (i32.load (i32.const 12)) (i32.const 1)))
    (i32.const 1))
  (func (export "run") (param i64) (result i32)
    (local f64 i32)
    (loop $next
      (call $fetch)
      (br_if $next (call_indirect (type $handler) (i32.load (i32.const 8)))))
    (i32.load (i32.const 12)))
  (func (export "pick") (param $case i32) (result i32)
    (block $two (block $one (block $zero
      (br_table $zero $one $two (local.get $case)))
      (return (i32.const 10)))
      (return (i32.const 11)))
    (i32.const 12)))
