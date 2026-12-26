package ai.lattice.jetbrains;

import com.google.gson.JsonObject;
import com.google.gson.JsonParseException;
import com.google.gson.JsonParser;
import java.io.IOException;
import java.net.URI;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Map;
import java.util.Optional;

record HostAddress(URI origin, String token) {
  private static final String SCHEMA = "lattice.host.v1";

  static Path place(Map<String, String> environment) {
    String told = environment.getOrDefault("LATTICEAI_HOST_DISCOVERY", "").strip();
    return told.isEmpty()
        ? Path.of(System.getProperty("user.home"), ".ltcai", "host.json")
        : Path.of(told);
  }

  static Optional<HostAddress> read(Path file) {
    try {
      JsonObject record = JsonParser.parseString(Files.readString(file)).getAsJsonObject();
      int port = record.get("port").getAsInt();
      String origin = "http://127.0.0.1:" + port;
      if (!SCHEMA.equals(record.get("schema").getAsString())
          || port < 1
          || port > 65535
          || !origin.equals(record.get("origin").getAsString())) {
        return Optional.empty();
      }
      String token =
          record.has("token") && record.get("token").isJsonPrimitive()
              ? record.get("token").getAsString().strip()
              : "";
      return Optional.of(new HostAddress(URI.create(origin), token));
    } catch (IOException | JsonParseException | IllegalStateException | NullPointerException
        | NumberFormatException | UnsupportedOperationException error) {
      return Optional.empty();
    }
  }
}
