#pragma once

#include <cstdint>
#include <map>
#include <optional>
#include <string>
#include <string_view>
#include <variant>
#include <vector>

namespace protunel::json {

struct Value;
using Array = std::vector<Value>;
using Object = std::map<std::string, Value>;

struct Value
{
    using Storage = std::variant<std::nullptr_t, bool, int64_t, double, std::string, Array, Object>;
    Storage data;

    Value() : data(nullptr) {}
    Value(std::nullptr_t) : data(nullptr) {}
    Value(bool b) : data(b) {}
    Value(int v) : data(static_cast<int64_t>(v)) {}
    Value(int64_t v) : data(v) {}
    Value(double v) : data(v) {}
    Value(const char *s) : data(std::string(s)) {}
    Value(std::string s) : data(std::move(s)) {}
    Value(Array a) : data(std::move(a)) {}
    Value(Object o) : data(std::move(o)) {}

    bool is_null() const { return std::holds_alternative<std::nullptr_t>(data); }
    bool is_bool() const { return std::holds_alternative<bool>(data); }
    bool is_int() const { return std::holds_alternative<int64_t>(data); }
    bool is_double() const { return std::holds_alternative<double>(data); }
    bool is_number() const { return is_int() || is_double(); }
    bool is_string() const { return std::holds_alternative<std::string>(data); }
    bool is_array() const { return std::holds_alternative<Array>(data); }
    bool is_object() const { return std::holds_alternative<Object>(data); }

    bool as_bool() const { return std::get<bool>(data); }
    int64_t as_int() const { return std::get<int64_t>(data); }
    double as_double() const { return is_int() ? static_cast<double>(as_int()) : std::get<double>(data); }
    const std::string &as_string() const { return std::get<std::string>(data); }
    std::string &as_string_mut() { return std::get<std::string>(data); }
    const Array &as_array() const { return std::get<Array>(data); }
    Array &as_array_mut() { return std::get<Array>(data); }
    const Object &as_object() const { return std::get<Object>(data); }
    Object &as_object_mut() { return std::get<Object>(data); }

    const Value *find(const std::string &key) const
    {
        if (!is_object())
            return nullptr;
        const auto &obj = as_object();
        auto it = obj.find(key);
        return it == obj.end() ? nullptr : &it->second;
    }

    // Zeroize all string leaves recursively (for wiping parsed secrets).
    void zeroize() noexcept;
};

// Strict UTF-8 validation per RFC 3629.
bool is_valid_utf8(std::string_view s) noexcept;

// Parse a single UTF-8 JSON value. Returns std::nullopt and sets err on failure.
std::optional<Value> parse(std::string_view input, std::string &err);

// Serialize a Value to compact single-line JSON (no trailing newline).
std::string dump(const Value &v);

// Escape a UTF-8 string for JSON (without surrounding quotes).
std::string escape_string(std::string_view s);

} // namespace protunel::json
