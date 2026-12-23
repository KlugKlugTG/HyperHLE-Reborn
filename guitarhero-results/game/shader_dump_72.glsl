precision highp int;
//EntryPoint downsamplePS
#define downsamplePS main
#define BLOOM 0
// Downsample

#ifdef GL_ES
precision highp float;
#endif

uniform highp sampler2D _colorTexture;

#if BLOOM
uniform float _bloomThreshold;
#endif

varying vec2 v_TexCoord;

void main()
{
#if BLOOM
	highp vec4 color = max(texture2D(_colorTexture, v_TexCoord) - 
		vec4(_bloomThreshold, _bloomThreshold, _bloomThreshold, 0.0), 0.0);
	gl_FragColor = color;
#else
	gl_FragColor = texture2D(_colorTexture, v_TexCoord);
#endif
}