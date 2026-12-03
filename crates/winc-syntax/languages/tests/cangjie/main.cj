package demo
import std.collection.*

/* outer /* nested */ comment */
public struct User {
    let name: String
    init(name: String) {
        this.name = name
    }
}

main() {
    let n: Int64 = 42
    let raw = ##'${n}\n'##
    let greeting = "Hello ${User('CJ').name}"
    let rune = r'字'
    let multiline = """
        ${n}
        """
    println(greeting)
}
