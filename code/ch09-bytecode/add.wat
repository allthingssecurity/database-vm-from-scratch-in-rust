;; c = a + b on WebAssembly's stack machine: the operands go onto the
;; stack, i64.add pops two and pushes the sum, local.set pops it.
(module
  (func (export "add") (param $a i64) (param $b i64) (result i64)
    (local $c i64)
    local.get $a
    local.get $b
    i64.add
    local.set $c
    local.get $c))
