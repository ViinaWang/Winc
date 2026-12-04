package demo
import std.collection.*

/* outer /* nested */ comment */
public struct User {
    public let name: String
    public init(name: String) {
        this.name = name
    }
}

func 求和(a: Int64, b: Int64): Int64 {
    a + b
}

main() {
    let n: Int64 = 求和(40, 2)
    let `while` = 1.5e-2
    let 数组: Array<Int64> = [n]
    let raw = ##'${n}\n'##
    let greeting = "Hello ${User('CJ').name}"
    let rune = r'字'
    let multiline = """
        ${n}
        """
    println(greeting)
    println("${数组[0]} ${`while`} ${raw} ${rune} ${multiline}")
}
