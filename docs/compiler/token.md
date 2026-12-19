### Comment

| Token   | SymbolName        | Token     | SymbolName       |
|---------|-------------------|-----------|------------------|
| `//...` | SingleLineComment | `/*...*/` | MultiLineComment |

### Literal

| Token | SymbolName   | Token | SymbolName | Token   | SymbolName    |
|-------|--------------|-------|------------|---------|---------------|
| `1.5` | FloatLiteral | `123` | IntLiteral | `"abc"` | StringLiteral |

整数统一使用 `IntLiteral`。词法分析器检查 `0x`、`0b`、`0o` 及其大写前缀对应的数字和分隔符，将带前缀的值转为十进制文本，并去掉整数中的下划线。解析器、常量求值和类型推断共用该文本。源码区间仍覆盖原始字面量，供诊断和格式化使用。

### Operators

| Token | SymbolName  | Token | SymbolName | Token  | SymbolName     |
|-------|-------------|-------|------------|--------|----------------|
| `=`   | Assign      | `@`   | AddressOf  | `$`    | Dereference    |
| `->`  | Arrow       | `.`   | Dot        | `,`    | Comma          |
| `:`   | Colon       | `::`  | ColonColon | `+`    | Plus           |
| `-`   | Minus       | `*`   | Multi      | `/`    | Div            |
| `%`   | Mod         | `==`  | Equal      |        |                |
| `!=`  | NotEqual    |       |            |        |                |
| `>`   | RAngle      | `<`   | LAngle     | `>=`   | GreaterOrEqual |
| `<=`  | LessOrEqual | `&&`  | LogicalAnd | `\|\|` | LogicalOr      |
| `!`   | LogicalNot  |       |            |        |                |

### Other

| Token | SymbolName     | Token | SymbolName   | Token | SymbolName   |
|-------|----------------|-------|--------------|-------|--------------|
| `#[`  | AttributeStart | `]#`  | AttributeEnd | `\|>` | Pipe         |
| `=>`  | FatArrow       | `_`   | Default      | `(`   | LParen       |
| `)`   | RParen         | `{`   | LBrace       | `}`   | RBrace       |
| `;`   | Semicolon      | `[`   | LeftBracket  | `]`   | RightBracket |

### Keywords

| Token       | SymbolName | Token    | SymbolName | Token      | SymbolName |
|-------------|------------|----------|------------|------------|------------|
| `func`      | Function   | `var`    | Variable   | `const`    | Constant   |
| `unit`      | Unit       | `using`  | Using      | `generic`  | Generic    |
| `enum`      | Enum       | `import` | Import     | `export`   | Export     |
| `pub`       | Public     | `global` | Global     | `mut`      | Mut        |
| `in`        | In         | `true`   | True       | `false`    | False      |
| `if`        | If         | `else`   | Else       | `while`    | While      |
| `for`       | For        | `break`  | Break      | `continue` | Continue   |
| `match`     | Match      | `return` | Return     | `null`     | Null       |
| `anonymous` | Anonymous  | `...`    | VarList    |            |            |

### Identifier

| Token  | SymbolName |
|--------|------------|
| `name` | Ident      |
