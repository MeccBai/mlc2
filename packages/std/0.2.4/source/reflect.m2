export macro<T> func dump!(self) {
    const name = std::meta::type_name<T>();

    std::print!("{}:{{ ",name);

    static for member in std::meta::members_of<T>() {
        std::meta::assert(member.type,std::fmt::Display);

        std::print!("{}:{} ",
            std::meta::str(member.name),
            self->std::meta::replace(member.name)
        );
    }

    std::print!("}}");
}

export macro<T> func format!(self) -> std::String {
    var format_str = std::String::new();
    const name = std::meta::type_name<T>();

    format_str.concat(std::format!("{}:{{ ",name));

    static for member in std::meta::members_of<T>() {
        std::meta::assert(member.type,std::fmt::Display);

        format_str.concat(std::format!("{}:{} ",
            std::meta::str(member.name),
            self->std::meta::replace(member.name)
        ));
    }

    format_str.concat(std::format!("}}"));

    return format_str;
}

