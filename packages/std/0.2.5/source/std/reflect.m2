import std::meta;
import std::fmt;

export macro<T> func dump!(self) {
    const name = std::meta::type_name<T>();

    std::fmt::print!("{}:{{ ",name);

    static for member in std::meta::members_of<T>() {
        { 
            member.type,std::fmt::Display 
        } |> std::meta::require_check |> std::meta::assert;

        std::fmt::print!("{}:{} ",
            std::meta::str(member.name),
            self->std::meta::replace(member.name)
        );
    }

    std::fmt::print!("}}");
}

export macro<T> func format!(self) -> std::String {
    var format_str = std::String::new();
    const name = std::meta::type_name<T>();

    format_str.concat(std::fmt::format!("{}:{{ ",name));

    static for member in std::meta::members_of<T>() {

        { 
            member.type,std::fmt::Display 
        } |> std::meta::require_check |> std::meta::assert;

        format_str.concat(std::fmt::format!("{}:{} ",
            std::meta::str(member.name),
            self->std::meta::replace(member.name)
        ));
    }

    format_str.concat(std::fmt::format!("}}"));

    return format_str;
}

