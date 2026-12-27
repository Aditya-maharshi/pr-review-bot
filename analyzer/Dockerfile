FROM python:3.12-slim
WORKDIR /app
COPY pyproject.toml ./
COPY src ./src
COPY prompts ./prompts
RUN pip install --no-cache-dir .
EXPOSE 8001
CMD ["uvicorn", "analyzer.app:app", "--host", "0.0.0.0", "--port", "8001"]
